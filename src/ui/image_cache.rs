//! Bounded LRU cache for decoded cover art.
//!
//! GPUI's [`gpui::RetainAllImageCache`] never evicts: every decoded image stays
//! in memory (and keeps its sprite-atlas texture) for the process lifetime.
//! The `img()` element without an explicit cache is worse still — its decoded
//! image is held by the app asset cache forever. Cover art is the one payload
//! that grows with every album/artist page a user visits, so entering pages
//! used to increase RSS by the decoded size of each new hero/row cover.
//!
//! [`BoundedImageCache`] implements [`gpui::ImageCache`] with three release
//! rules. An image that no element has requested for a couple of frames is
//! unloaded: leaving a page (or closing an overlay) drops its covers instead
//! of keeping them resident until some later page happens to need the memory.
//! A decoded-byte budget (default 96 MiB) backstops a single screen that
//! really does paint more than that at once. Finally, a small number of the
//! most recently painted **large** covers (the page hero, fullscreen art, the
//! playing cover) stay warm across page changes (`MUSIKA_IMAGE_CACHE_WARM`,
//! default 3): bouncing album -> artist -> album must not re-decode the same
//! image. Everything else still follows the stale-frame rule, and eviction
//! drops the image from the window sprite atlas with
//! [`gpui::App::drop_image`], so neither the CPU pixels nor the texture
//! survive. Only decoded bytes are counted (not the file size): that is the
//! number that matters for RSS.
//!
//! The cache stores no path or URL knowledge; callers hand it a `Resource`
//! through the same `img` element path every surface already uses. The one
//! app-wide cache entity is installed as the root render's image cache, so
//! every cover `img()` in the tree inherits it. Local cover files do not go
//! through that path at all: [`super::fast_image`] decodes them for the
//! painted size and hands back a ready [`RenderImage`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use futures_util::FutureExt as _;
use gpui::{
    App, AppContext, Asset, AssetLogger, Entity, ImageAssetLoader, ImageCache, ImageCacheError,
    RenderImage, Resource, Window, hash,
};

use super::fast_image::{self, quantize_edge};

/// Decoded RGBA budget for cover art. Covers are now decoded at their painted
/// size, so this is a backstop rather than the per-page peak: 48 MiB comfortably
/// holds every visible cover (and 3 warm heroes at the 2048 px cap) while
/// refusing unbounded history.
pub(crate) const DEFAULT_BUDGET_MIB: usize = 48;
const MIN_BUDGET_MIB: usize = 8;
const MAX_BUDGET_MIB: usize = 512;
const BYTES_PER_MIB: usize = 1024 * 1024;

/// Rendered frames an image may go unpainted before it is unloaded. Visible
/// covers are requested on every rendered frame (layout and paint), so two
/// frames of grace covers a page transition without re-decoding the screen it
/// just moved to; frame counting (not wall clock) means an idle window keeps
/// the cover it is showing.
const STALE_FRAMES: u64 = 2;

/// Decoded covers kept resident even when nothing currently paints them.
///
/// The open page's row thumbnails are cheap to reload, but a hero is a real
/// decode. Bouncing between an album and its artist (album -> artist -> album
/// -> ...) or reopening the fullscreen cover otherwise re-decodes the same
/// image every time. The last few large covers stay warm instead; everything
/// else is still released two frames after it stops being painted.
pub(crate) const DEFAULT_WARM_SLOTS: usize = 3;
const MAX_WARM_SLOTS: usize = 8;
/// Completed image loads kept for the HUD's average load-time reading.
const LOAD_SAMPLE_WINDOW: usize = 128;
/// Smallest decode edge worth keeping warm. Row/player thumbnails (64-384 px)
/// are cheap to re-decode and would otherwise crowd the hero slots.
const WARM_MIN_EDGE: u32 = 512;

/// Absolute longest edge decoded for a local cover file, independent of the
/// display size. 2048 px (16 MiB max BGRA) stays pixel-sharp even on 4K HiDPI
/// fullscreen covers while cutting peak single-texture memory 4x vs 4096 px.
const DECODE_MAX_EDGE: u32 = 2048;
const DECODE_MIN_EDGE: u32 = 512;
const DECODE_MAX_EDGE_LIMIT: u32 = 8192;

/// Smallest long edge decoded for a painted cover. Row covers are ~40 logical
/// pixels, so this is already generous; the decoded texture is sized for the
/// screen, not for the source file.
const DISPLAY_DECODE_MIN_EDGE: u32 = 64;

/// Long edge (physical pixels) needed to paint a square cover at `logical`
/// points on a `scale_factor` display. One texture pixel per screen pixel is
/// enough for a static image; no supersampling is needed.
pub(crate) fn display_edge_for(logical: f32, scale_factor: f32) -> u32 {
    let edge = (logical.max(0.0) * scale_factor.max(1.0)).ceil();
    edge.clamp(DISPLAY_DECODE_MIN_EDGE as f32, DECODE_MAX_EDGE as f32) as u32
}

/// Creates the single app-wide cover cache.
///
/// `MUSIKA_IMAGE_CACHE_MB` overrides the budget (diagnostics and the memory
/// harness use it); the override is clamped so a typo cannot disable retention
/// or allocate unboundedly.
pub(crate) fn new_cache(cx: &mut App) -> Entity<BoundedImageCache> {
    let budget_mib = budget_mib();
    cx.new(|_| BoundedImageCache::new(budget_mib * BYTES_PER_MIB))
}

/// Requests that every resident cover be dropped at the start of the next
/// rendered frame, warm slots included.
///
/// The daemon's `Wiped { scope: "covers" }` handler runs on the UI event path
/// where neither a window nor an `App` borrow is available to unload textures,
/// so it can only flag the (single, app-wide) cache. [`BoundedImageCache::begin_frame`]
/// consumes the flag with the window in hand and defers the atlas drops until
/// after that frame has painted.
pub(crate) fn request_clear() {
    CLEAR_REQUESTED.store(true, Ordering::Relaxed);
}

/// Set by [`request_clear`]; consumed by the next frame start.
static CLEAR_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Parses the `MUSIKA_IMAGE_CACHE_WARM` override, clamped so a typo cannot
/// pin an unbounded number of covers or disable hero retention.
fn warm_slots_from(raw: Option<&str>) -> usize {
    raw.and_then(|raw| raw.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_WARM_SLOTS)
        .min(MAX_WARM_SLOTS)
}

fn budget_mib() -> usize {
    budget_mib_from(std::env::var("MUSIKA_IMAGE_CACHE_MB").ok().as_deref())
}

/// Parses the `MUSIKA_IMAGE_CACHE_MB` value, defaulting and clamping so a
/// typo can neither disable retention nor allocate unboundedly.
fn budget_mib_from(raw: Option<&str>) -> usize {
    raw.and_then(|raw| raw.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_BUDGET_MIB)
        .clamp(MIN_BUDGET_MIB, MAX_BUDGET_MIB)
}

/// Decoded images currently resident, and their bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CacheStats {
    pub entries: usize,
    pub bytes: usize,
    /// Loads served by an existing entry (the decode was reused).
    pub hits: u64,
    /// Loads that had to start a decode.
    pub misses: u64,
    /// Average wall time of the completed loads in the recent window,
    /// including provider fetch time for remote art.
    pub load_us: u64,
    /// Number of completed loads in that window.
    pub load_samples: usize,
}

/// Rolling window of completed image-load durations, in microseconds.
#[derive(Debug)]
struct LoadWindow {
    samples: [u64; LOAD_SAMPLE_WINDOW],
    head: usize,
    len: usize,
}

impl Default for LoadWindow {
    fn default() -> Self {
        Self {
            samples: [0; LOAD_SAMPLE_WINDOW],
            head: 0,
            len: 0,
        }
    }
}

impl LoadWindow {
    fn push(&mut self, micros: u64) {
        self.samples[self.head] = micros;
        self.head = (self.head + 1) % LOAD_SAMPLE_WINDOW;
        self.len = (self.len + 1).min(LOAD_SAMPLE_WINDOW);
    }

    fn average_us(&self) -> u64 {
        if self.len == 0 {
            return 0;
        }
        let sum: u64 = self.samples.iter().take(self.len).sum();
        sum / self.len as u64
    }

    fn samples(&self) -> usize {
        self.len
    }
}

/// Whether an entry may occupy a warm slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retain {
    Never,
    IfLarge,
    Always,
}

/// An [`ImageCache`] that unloads images nothing paints anymore.
pub(crate) struct BoundedImageCache {
    lru: LruBudget,
    entries: HashMap<u64, Entry>,
    /// Decode cache hit/miss counters: one miss per distinct cover resource,
    /// every other surface painting the same cover is a hit.
    hits: u64,
    misses: u64,
    /// Monotonic render-frame counter. A cache entity sees one `begin_frame`
    /// per rendered frame; loads during that frame mark their image as painted.
    frame: u64,
    /// Monotonic paint counter: recency for the warm slots, with a finer
    /// ordering than `frame` when several surfaces are painted in one frame.
    touch_seq: u64,
    /// Large decoded images retained across page changes (see
    /// [`DEFAULT_WARM_SLOTS`]).
    warm_slots: usize,
    /// Completed load durations for the debug HUD, written by the background
    /// decode/fetch task when it actually finishes.
    loads: Arc<Mutex<LoadWindow>>,
    /// Warm-slot keys cached for the current rendered frame. Every frame paints
    /// up to ~30 covers and runs three eviction passes; each of those queries
    /// used to sort every resident entry. Entry changes set `warm_frame` back to
    /// `None`, and a new frame always recomputes the set.
    warm_cache: HashSet<u64>,
    /// Frame number `warm_cache` was computed for; `None` invalidates it.
    warm_frame: Option<u64>,
}

/// One decode in flight. The task is owned by the cache entry, so dropping
/// the entry cancels the decode: a page navigation, an edge growth or a
/// budget eviction cannot leave a superseded 4000 px decode burning a
/// background thread for a cover nothing paints anymore.
type DecodeFuture =
    Pin<Box<dyn Future<Output = Result<Arc<RenderImage>, ImageCacheError>> + Send + 'static>>;

/// State of one cached cover.
enum EntryItem {
    Loading(DecodeFuture),
    Loaded(Result<Arc<RenderImage>, ImageCacheError>),
}

struct Entry {
    item: EntryItem,
    /// Frame whose layout/paint last asked for this image.
    last_used: u64,
    /// Paint-order recency, used to rank warm candidates.
    last_touch: u64,
    /// Long edge this local image was decoded for (0 for remote/stock images).
    /// A later surface needing a bigger texture re-decodes once.
    edge: u32,
    /// Whether this entry may occupy a warm slot across page changes.
    retain: bool,
}

impl BoundedImageCache {
    pub(crate) fn new(budget_bytes: usize) -> Self {
        Self {
            lru: LruBudget::new(budget_bytes),
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
            frame: 0,
            touch_seq: 0,
            warm_slots: warm_slots_from(std::env::var("MUSIKA_IMAGE_CACHE_WARM").ok().as_deref()),
            loads: Arc::new(Mutex::new(LoadWindow::default())),
            warm_cache: HashSet::new(),
            warm_frame: None,
        }
    }

    /// Overrides the warm-slot count; tests and diagnostics only.
    #[cfg(test)]
    pub(crate) fn set_warm_slots(&mut self, slots: usize) {
        self.warm_slots = slots.min(MAX_WARM_SLOTS);
    }

    /// Marks one entry as most recently painted.
    fn touch(&mut self, key: u64) {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        let touch_seq = self.touch_seq;
        let frame = self.frame;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = frame;
            entry.last_touch = touch_seq;
        }
        self.lru.touch(key);
    }

    /// Keys of the large decoded images protected from stale eviction.
    ///
    /// Cached per rendered frame: the result is recomputed at most once per
    /// frame and after any entry change, instead of sorting every resident entry
    /// on each of the frame's cover loads and eviction passes.
    fn refresh_warm_keys(&mut self) {
        if self.warm_frame != Some(self.frame) {
            self.warm_cache = compute_warm_keys(&self.entries, self.warm_slots);
            self.warm_frame = Some(self.frame);
        }
    }

    #[cfg(test)]
    fn warm_keys(&mut self) -> &HashSet<u64> {
        self.refresh_warm_keys();
        &self.warm_cache
    }

    /// Number of resident images (loading requests included).
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Decoded bytes currently counted against the budget.
    pub(crate) fn used_bytes(&self) -> usize {
        self.lru.used
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
    )]
    pub(crate) fn budget_bytes(&self) -> usize {
        self.lru.budget
    }

    pub(crate) fn stats(&self) -> CacheStats {
        let loads = self.loads.lock().unwrap_or_else(PoisonError::into_inner);
        CacheStats {
            entries: self.entries.len(),
            bytes: self.lru.used,
            hits: self.hits,
            misses: self.misses,
            load_us: loads.average_us(),
            load_samples: loads.samples(),
        }
    }

    /// Loads a resource and accounts for its decoded size once it resolves.
    ///
    /// No eviction happens here: this runs during layout/prepaint/paint, where
    /// dropping an image another element already painted this frame would blank
    /// it (or orphan its atlas texture). Release happens at frame start in
    /// [`BoundedImageCache::begin_frame`].
    pub(crate) fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_with_edge(resource, None, Retain::Never, window, cx)
    }

    /// Loads a cover painted at `display_edge` physical pixels. Local files
    /// smaller than that decode no further; local files decoded earlier for a
    /// smaller surface are re-decoded once when a larger surface needs them.
    pub(crate) fn load_display(
        &mut self,
        resource: &Resource,
        display_edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_with_edge(resource, Some(display_edge), Retain::IfLarge, window, cx)
    }

    /// Loads a hero/player-bar cover that stays warm across page changes even
    /// when it is currently not painted (the identity closure must resolve it
    /// again without a decode).
    pub(crate) fn load_display_retained(
        &mut self,
        resource: &Resource,
        display_edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_with_edge(resource, Some(display_edge), Retain::Always, window, cx)
    }

    /// Loads a cheap placeholder thumbnail. Previews never occupy a warm slot:
    /// they are a few KB and re-decoded instantly, while a warm slot must hold
    /// one of the large covers the user is actually navigating between.
    pub(crate) fn load_preview(
        &mut self,
        resource: &Resource,
        display_edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_with_edge(resource, Some(display_edge), Retain::Never, window, cx)
    }

    fn load_with_edge(
        &mut self,
        resource: &Resource,
        display_edge: Option<u32>,
        retain: Retain,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = hash(resource);
        let local = is_cappable(resource);
        let edge = if local {
            let max_edge = decode_max_edge();
            let requested = display_edge.unwrap_or(max_edge);
            // Decode edges are quantized so one decoded texture serves a
            // range of window sizes (hero -> fullscreen) instead of forcing a
            // new full decode for every pixel change.
            quantize_edge(requested.min(max_edge).max(DISPLAY_DECODE_MIN_EDGE))
        } else {
            0
        };
        let retain = match retain {
            Retain::Never => false,
            Retain::Always => true,
            // Remote provider art is already a "hero" resource: keep it warm
            // when a surface asked for it by display size.
            Retain::IfLarge => !local || edge >= WARM_MIN_EDGE,
        };
        if let Some(entry) = self.entries.get_mut(&key) {
            // A same-size or larger decode already serves this request. A
            // smaller one must grow once (the page hero at 400 px, then the
            // fullscreen cover at 900 px).
            if !(local && edge > entry.edge) {
                self.hits = self.hits.saturating_add(1);
                let retain_added = !entry.retain && retain;
                entry.retain |= retain;
                if retain_added {
                    // The entry may now qualify for a warm slot.
                    self.warm_frame = None;
                }
                let loaded = match &entry.item {
                    EntryItem::Loading(_) => None,
                    EntryItem::Loaded(result) => Some(result.clone()),
                };
                self.touch(key);
                return loaded;
            }
            self.unload(key, window, cx);
        }
        self.misses = self.misses.saturating_add(1);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let task = load_image_task(resource, cx, edge, Arc::clone(&self.loads), done_tx);
        self.entries.insert(
            key,
            Entry {
                item: EntryItem::Loading(task),
                last_used: self.frame,
                last_touch: 0,
                edge,
                retain,
            },
        );
        self.touch(key);
        // Wake the UI once, when this decode actually finishes. Polling used to
        // keep an animation-frame spin alive for the whole decode (a remote
        // fetch can take seconds); this foreground task is parked in the
        // meantime and asks for the single frame needed to settle the result.
        window
            .spawn(cx, async move |async_cx| {
                if done_rx.await.is_ok() {
                    _ = async_cx.update(|window, _| window.refresh());
                }
            })
            .detach();
        None
    }

    /// Settles every in-flight decode that has finished and records the decoded
    /// size of the results.
    ///
    /// Decodes run on the background executor and wake the UI through the
    /// per-request completion notification; this pass runs once at frame start
    /// ([`BoundedImageCache::begin_frame`]) so a frame that paints 30 covers
    /// cannot rescan the whole entry map 30 times. Settling an orphaned result
    /// (a page navigated away from, a closed overlay) also keeps it from
    /// holding decoded bytes forever.
    fn settle_loading(&mut self) {
        let loading: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.item, EntryItem::Loading(_)))
            .map(|(key, _)| *key)
            .collect();
        let mut settled = false;
        for key in loading {
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            let mut finished = None;
            if let EntryItem::Loading(future) = &mut entry.item {
                finished = (&mut *future).now_or_never();
            }
            let Some(result) = finished else {
                continue;
            };
            let bytes = result.as_ref().map_or(0, image_bytes);
            _ = self.lru.record(key, bytes);
            entry.item = EntryItem::Loaded(result);
            settled = true;
        }
        if settled {
            // A loading entry is not a warm candidate; a loaded one may be.
            self.warm_frame = None;
        }
    }

    /// Releases the retired page's covers immediately, keeping the warm slots.
    ///
    /// Called when the open page identity changes. Row thumbnails, collage
    /// panes and previews are cheap to reload, so they are dropped at once
    /// instead of waiting for the stale-frame grace; the last few large covers
    /// (page heroes, fullscreen art, the playing cover) stay resident so
    /// album -> artist -> album does not re-decode them.
    pub(crate) fn purge_retired(&mut self, window: &mut Window, cx: &mut App) {
        self.refresh_warm_keys();
        let keys: Vec<u64> = self
            .entries
            .keys()
            .copied()
            .filter(|key| !self.warm_cache.contains(key))
            .collect();
        for key in keys {
            self.unload(key, window, cx);
        }
        self.shrink_if_slack();
    }

    /// Starts a render frame and unloads images nothing painted for a while.
    ///
    /// A page transition replaces the whole body in one frame: the retired
    /// page's hero and row covers are not requested again, so the next frames
    /// release them here instead of keeping them until the budget forces them
    /// out.
    pub(crate) fn begin_frame(&mut self, window: &mut Window, cx: &mut App) {
        self.frame = self.frame.wrapping_add(1);
        if CLEAR_REQUESTED.swap(false, Ordering::Relaxed) {
            // The cover store was wiped: no decoded texture is reusable, not
            // even a warm one.
            self.unload_all(window, cx);
        }
        self.settle_loading();
        self.evict_stale(window, cx);
        self.evict_budget(window, cx);
    }

    /// Unloads every resident cover, warm slots included.
    fn unload_all(&mut self, window: &mut Window, cx: &mut App) {
        let keys: Vec<u64> = self.entries.keys().copied().collect();
        for key in keys {
            self.unload(key, window, cx);
        }
        self.shrink_if_slack();
    }

    /// Reclaims hash-table and deque slack after a large scroll/purge burst.
    fn shrink_if_slack(&mut self) {
        let floor = self.entries.len().max(32);
        if self.entries.capacity() > floor * 4 {
            self.entries.shrink_to(floor);
        }
        self.lru.shrink_if_slack();
    }

    /// Drops images that have not been requested for [`STALE_FRAMES`] frames.
    ///
    /// This runs before layout, so an image painted later in the same frame is
    /// still `STALE_FRAMES` behind and survives; one requested this frame is
    /// never a candidate.
    fn evict_stale(&mut self, window: &mut Window, cx: &mut App) {
        let frame = self.frame;
        self.refresh_warm_keys();
        let stale: Vec<u64> = self
            .entries
            .iter()
            .filter(|(key, entry)| {
                is_stale(frame, entry.last_used) && !self.warm_cache.contains(key)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            self.unload(key, window, cx);
        }
    }

    /// Drops least-recently-used loaded images until the budget holds.
    ///
    /// This runs at frame start, before anything is laid out or painted this
    /// frame, so it can never yank an image out from under a paint already in
    /// progress. Loading entries are skipped: dropping their task would discard
    /// an in-flight decode that the requesting frame still needs, and it costs
    /// no decoded bytes yet.
    fn evict_budget(&mut self, window: &mut Window, cx: &mut App) {
        while self.lru.over_budget() {
            let frame = self.frame;
            self.refresh_warm_keys();
            let evictable = |key: u64| {
                matches!(
                    self.entries.get(&key),
                    Some(Entry {
                        item: EntryItem::Loaded(_),
                        last_used,
                        ..
                    }) if *last_used < frame
                )
            };
            // Prefer dropping non-warm images; if only warm ones are left, the
            // decoded-byte budget is a hard cap and they go too.
            let key = self
                .lru
                .eviction_candidate(|key| evictable(key) && !self.warm_cache.contains(&key))
                .or_else(|| self.lru.eviction_candidate(evictable));
            let Some(key) = key else {
                break;
            };
            self.unload(key, window, cx);
        }
    }

    /// Removes one entry, its byte accounting and (when decoded) its atlas
    /// texture. A still-loading entry is cancelled: dropping the owned task
    /// aborts the background decode instead of letting it finish unobserved.
    #[expect(
        clippy::needless_pass_by_ref_mut,
        reason = "the cache threads one `&mut Window` through its frame and load entry points; unload only reads it for the deferred drop, and splitting the signature would not simplify any caller"
    )]
    fn unload(&mut self, key: u64, window: &mut Window, cx: &mut App) {
        let Some(entry) = self.entries.remove(&key) else {
            return;
        };
        _ = self.lru.remove(key);
        self.warm_frame = None;
        let EntryItem::Loaded(Ok(image)) = entry.item else {
            return;
        };
        // Drop after the frame is painted: an image unloaded from a load path
        // may still be painted by an element later in the same frame, and
        // dropping its atlas texture mid-frame blanks that surface.
        window.defer(cx, move |window, cx| {
            cx.drop_image(image, Some(window));
        });
    }
}

impl ImageCache for BoundedImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        BoundedImageCache::load(self, resource, window, cx)
    }
}

/// Keys of the most recently painted large decoded covers, up to `slots`.
fn compute_warm_keys(entries: &HashMap<u64, Entry>, slots: usize) -> HashSet<u64> {
    if slots == 0 {
        return HashSet::new();
    }
    let mut candidates: Vec<(u64, u64)> = entries
        .iter()
        .filter(|(_, entry)| entry.retain && matches!(entry.item, EntryItem::Loaded(_)))
        .map(|(key, entry)| (*key, entry.last_touch))
        .collect();
    candidates.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.1));
    candidates
        .into_iter()
        .take(slots)
        .map(|(key, _)| key)
        .collect()
}

/// Whether an image last requested on `last_used` may be unloaded at `frame`.
///
/// Frame numbers only advance when the UI actually renders, so an idle window
/// does not age covers: a paused app that renders no frames keeps the image it
/// showed, and the first frame after a key press still sees `diff == 1`.
fn is_stale(frame: u64, last_used: u64) -> bool {
    frame.saturating_sub(last_used) >= STALE_FRAMES
}

/// Builds the loading task for one image: local files decode through the
/// display-sized fast decoder; everything else (remote provider art, embedded
/// assets) keeps gpui's stock loader. `done` is signalled when the decode
/// finishes, so the UI can be woken exactly once per load instead of spinning
/// animation frames while the decode is in flight.
fn load_image_task(
    resource: &Resource,
    cx: &mut App,
    max_edge: u32,
    loads: Arc<Mutex<LoadWindow>>,
    done: tokio::sync::oneshot::Sender<()>,
) -> DecodeFuture {
    let started = Instant::now();
    let Some(path) = cappable_path(resource) else {
        let future = AssetLogger::<ImageAssetLoader>::load(resource.clone(), cx);
        return Box::pin(cx.background_executor().spawn(async move {
            let result = future.await;
            record_load(&loads, started);
            _ = done.send(());
            result
        }));
    };
    let max_edge = if max_edge == 0 {
        decode_max_edge()
    } else {
        max_edge
    };
    Box::pin(cx.background_executor().spawn(async move {
        let result = fast_image::decode_for_display(&path, max_edge);
        record_load(&loads, started);
        _ = done.send(());
        result
    }))
}

/// Records one completed image load for the debug HUD.
fn record_load(loads: &Mutex<LoadWindow>, started: Instant) {
    let micros = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
    loads
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(micros);
}

/// Whether `resource` is a local image eligible for [`decode_capped_file`].
/// Animated cover formats (GIF) and SVG-backed assets keep gpui's loader.
fn is_cappable(resource: &Resource) -> bool {
    let Resource::Path(path) = resource else {
        return false;
    };
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    extension.eq_ignore_ascii_case("jpg")
        || extension.eq_ignore_ascii_case("jpeg")
        || extension.eq_ignore_ascii_case("png")
        || extension.eq_ignore_ascii_case("webp")
        || extension.eq_ignore_ascii_case("bmp")
        || extension.eq_ignore_ascii_case("tif")
        || extension.eq_ignore_ascii_case("tiff")
}

/// Local files that decode through [`decode_capped_file`].
fn cappable_path(resource: &Resource) -> Option<Arc<std::path::Path>> {
    if !is_cappable(resource) {
        return None;
    }
    let Resource::Path(path) = resource else {
        return None;
    };
    Some(Arc::clone(path))
}

fn decode_max_edge() -> u32 {
    static MAX_EDGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MAX_EDGE
        .get_or_init(|| decode_edge_from(std::env::var("MUSIKA_COVER_MAX_EDGE").ok().as_deref()))
}

/// Parses the decode-cap override, defaulting and clamping so a typo can
/// neither reintroduce the pathological single-image spike nor blur covers.
fn decode_edge_from(raw: Option<&str>) -> u32 {
    raw.and_then(|raw| raw.trim().parse::<u32>().ok())
        .unwrap_or(DECODE_MAX_EDGE)
        .clamp(DECODE_MIN_EDGE, DECODE_MAX_EDGE_LIMIT)
}

/// Decodes one local cover for a surface painted at `max_edge` physical px.
///
/// Kept as the cache/benchmark entry point; [`fast_image::decode_for_display`]
/// owns the DCT-scaled JPEG path, SIMD resize and display-derivative cache.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the GPUI unit tests exercise this helper")
)]
pub(crate) fn decode_capped_file(
    path: &std::path::Path,
    max_edge: u32,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    fast_image::decode_for_display(path, max_edge)
}

/// Decoded byte length of an image, across all its frames.
fn image_bytes(image: &Arc<RenderImage>) -> usize {
    (0..image.frame_count()).fold(0, |total, frame| {
        total.saturating_add(image.as_bytes(frame).map_or(0, <[u8]>::len))
    })
}

/// LRU order plus decoded-byte accounting, split out from GPUI so the eviction
/// policy is testable without a window or a real image.
#[derive(Debug)]
struct LruBudget {
    budget: usize,
    used: usize,
    bytes: HashMap<u64, usize>,
    /// Front is least recently used; `touch` moves a key to the back.
    order: VecDeque<u64>,
}

impl LruBudget {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            bytes: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Marks `key` as most recently used, inserting it when new.
    fn touch(&mut self, key: u64) {
        if let Some(position) = self.order.iter().position(|existing| *existing == key) {
            self.order.remove(position);
        }
        self.order.push_back(key);
    }

    /// Records the decoded size of `key`; returns `true` when the used total
    /// changed. A `Loading` or failed entry records zero bytes.
    fn record(&mut self, key: u64, bytes: usize) -> bool {
        let previous = self.bytes.insert(key, bytes).unwrap_or(0);
        let before = self.used;
        self.used = self.used.saturating_sub(previous).saturating_add(bytes);
        self.used != before
    }

    /// Forgets `key`, returning the bytes it accounted for.
    fn remove(&mut self, key: u64) -> usize {
        let removed = self.bytes.remove(&key).unwrap_or(0);
        self.used = self.used.saturating_sub(removed);
        if let Some(position) = self.order.iter().position(|existing| *existing == key) {
            self.order.remove(position);
        }
        removed
    }

    fn over_budget(&self) -> bool {
        self.used > self.budget
    }

    /// Oldest key accepted by `is_loaded`; loading entries are skipped.
    fn eviction_candidate(&self, is_loaded: impl Fn(u64) -> bool) -> Option<u64> {
        self.order.iter().copied().find(|key| is_loaded(*key))
    }

    fn shrink_if_slack(&mut self) {
        let floor = self.bytes.len().max(32);
        if self.bytes.capacity() > floor * 4 {
            self.bytes.shrink_to(floor);
        }
        let order_floor = self.order.len().max(32);
        if self.order.capacity() > order_floor * 4 {
            self.order.shrink_to(order_floor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_edge_tracks_screen_pixels() {
        assert_eq!(display_edge_for(40.0, 1.0), 64);
        assert_eq!(display_edge_for(400.0, 1.0), 400);
        assert_eq!(display_edge_for(400.0, 2.0), 800);
        assert_eq!(display_edge_for(10_000.0, 2.0), DECODE_MAX_EDGE);
    }

    #[test]
    fn evicts_least_recently_used_until_the_budget_holds() {
        let mut lru = LruBudget::new(8);
        for (key, bytes) in [(1, 3), (2, 3), (3, 3)] {
            lru.touch(key);
            assert!(lru.record(key, bytes));
        }
        assert!(
            lru.over_budget(),
            "9 decoded bytes exceed the 8 byte budget"
        );
        assert_eq!(lru.eviction_candidate(|_| true), Some(1));
        lru.remove(1);
        assert!(!lru.over_budget());
        assert_eq!(lru.used, 6);
    }

    #[test]
    fn touching_protects_a_key_from_eviction() {
        let mut lru = LruBudget::new(8);
        for key in 1..=3 {
            lru.touch(key);
            _ = lru.record(key, 3);
        }
        lru.touch(1);
        assert_eq!(
            lru.eviction_candidate(|_| true),
            Some(2),
            "1 is now newer than 2"
        );
        lru.remove(2);
        assert_eq!(lru.eviction_candidate(|_| true), Some(3));
    }

    #[test]
    fn failed_entries_cost_no_bytes_and_evict_first() {
        let mut lru = LruBudget::new(4);
        lru.touch(1);
        assert!(!lru.record(1, 0), "a miss records no bytes");
        lru.touch(2);
        _ = lru.record(2, 4);
        assert!(!lru.over_budget());
        assert_eq!(lru.eviction_candidate(|_| true), Some(1));
    }

    #[test]
    fn removing_a_key_returns_its_bytes_and_forgets_the_order_entry() {
        let mut lru = LruBudget::new(16);
        lru.touch(7);
        _ = lru.record(7, 5);
        assert_eq!(lru.remove(7), 5);
        assert_eq!(lru.remove(7), 0, "removal is idempotent");
        assert_eq!(lru.used, 0);
        assert_eq!(lru.eviction_candidate(|_| true), None);
    }

    #[test]
    fn decode_cap_override_is_clamped() {
        assert_eq!(decode_edge_from(None), DECODE_MAX_EDGE);
        assert_eq!(decode_edge_from(Some("100")), DECODE_MIN_EDGE);
        assert_eq!(decode_edge_from(Some(" 2048 ")), 2048);
        assert_eq!(decode_edge_from(Some("99999")), DECODE_MAX_EDGE_LIMIT);
        assert_eq!(decode_edge_from(Some("junk")), DECODE_MAX_EDGE);
    }

    fn temp_image(name: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!(
            "musika-decode-{}-{stamp}-{name}",
            std::process::id()
        ))
    }

    fn write_jpeg(width: u32, height: u32, pixel: [u8; 3]) -> std::path::PathBuf {
        let path = temp_image("cover.jpg");
        let image = image::RgbImage::from_pixel(width, height, image::Rgb(pixel));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut bytes, image::ImageFormat::Jpeg)
            .expect("encode fixture");
        std::fs::write(&path, bytes.into_inner()).expect("write fixture");
        path
    }

    #[test]
    fn oversized_photos_decode_downscaled_and_small_ones_untouched() {
        let large = write_jpeg(5000, 2500, [10, 20, 30]);
        let decoded = decode_capped_file(&large, 4096).expect("decode large fixture");
        let size = decoded.size(0);
        assert_eq!((size.width.0, size.height.0), (4096, 2048));
        // gpui expects BGRA; the RGB fixture becomes B,G,R,A after the swap.
        let first = &decoded.as_bytes(0).expect("frame bytes")[..4];
        assert_eq!(first, [30, 20, 10, 255]);
        _ = std::fs::remove_file(&large);

        let small = write_jpeg(320, 200, [1, 2, 3]);
        let decoded = decode_capped_file(&small, 4096).expect("decode small fixture");
        let size = decoded.size(0);
        assert_eq!((size.width.0, size.height.0), (320, 200));
        _ = std::fs::remove_file(&small);
    }

    #[test]
    fn budget_override_is_clamped() {
        assert_eq!(budget_mib_from(None), DEFAULT_BUDGET_MIB);
        assert_eq!(budget_mib_from(Some("0")), MIN_BUDGET_MIB);
        assert_eq!(budget_mib_from(Some(" 32 ")), 32);
        assert_eq!(budget_mib_from(Some("99999")), MAX_BUDGET_MIB);
        assert_eq!(budget_mib_from(Some("junk")), DEFAULT_BUDGET_MIB);
    }

    #[test]
    fn recording_the_same_size_twice_does_not_double_count() {
        let mut lru = LruBudget::new(16);
        lru.touch(4);
        assert!(lru.record(4, 3));
        assert!(!lru.record(4, 3), "an unchanged size changes nothing");
        assert_eq!(lru.used, 3);
        assert!(lru.record(4, 5));
        assert_eq!(lru.used, 5, "a resize replaces the old total");
    }

    #[test]
    fn an_image_is_unloaded_only_after_two_rendered_frames() {
        assert!(!is_stale(10, 10), "requested in this frame");
        assert!(!is_stale(11, 10), "one frame of grace covers a transition");
        assert!(
            is_stale(12, 10),
            "left page is released on the second frame"
        );
        assert!(
            !is_stale(9, 10),
            "a future stamp (counter wrap) is not stale"
        );
        assert!(!is_stale(0, 0));
    }

    #[test]
    fn warm_slot_count_parses_and_clamps() {
        assert_eq!(warm_slots_from(None), DEFAULT_WARM_SLOTS);
        assert_eq!(warm_slots_from(Some("0")), 0);
        assert_eq!(warm_slots_from(Some(" 2 ")), 2);
        assert_eq!(warm_slots_from(Some("99")), MAX_WARM_SLOTS);
        assert_eq!(warm_slots_from(Some("junk")), DEFAULT_WARM_SLOTS);
    }

    fn insert_loaded(cache: &mut BoundedImageCache, key: u64, retain: bool, last_touch: u64) {
        cache.entries.insert(
            key,
            Entry {
                item: EntryItem::Loaded(Err(ImageCacheError::Io(Arc::new(std::io::Error::other(
                    "test image",
                ))))),
                last_used: 0,
                last_touch,
                edge: 512,
                retain,
            },
        );
    }

    fn insert_loading(cache: &mut BoundedImageCache, key: u64, retain: bool) {
        let error = ImageCacheError::Io(Arc::new(std::io::Error::other("test image")));
        cache.entries.insert(
            key,
            Entry {
                item: EntryItem::Loading(Box::pin(std::future::ready(Err::<Arc<RenderImage>, _>(
                    error,
                )))),
                last_used: 0,
                last_touch: 0,
                edge: 512,
                retain,
            },
        );
    }

    #[test]
    fn warm_keys_keep_the_most_recently_painted_large_covers() {
        let mut cache = BoundedImageCache::new(8 * BYTES_PER_MIB);
        cache.set_warm_slots(2);
        insert_loaded(&mut cache, 1, true, 10);
        insert_loaded(&mut cache, 2, true, 30);
        insert_loaded(&mut cache, 3, false, 50);
        insert_loaded(&mut cache, 4, true, 20);
        insert_loaded(&mut cache, 5, false, 40);
        assert_eq!(cache.warm_keys().clone(), HashSet::from([2, 4]));
    }

    #[test]
    fn zero_warm_slots_disable_retention() {
        let mut cache = BoundedImageCache::new(8 * BYTES_PER_MIB);
        cache.set_warm_slots(0);
        insert_loaded(&mut cache, 1, true, 10);
        assert!(cache.warm_keys().is_empty());
    }

    #[test]
    fn warm_keys_are_recomputed_once_per_frame_not_once_per_query() {
        let mut cache = BoundedImageCache::new(8 * BYTES_PER_MIB);
        cache.set_warm_slots(1);
        insert_loaded(&mut cache, 1, true, 10);
        assert_eq!(cache.warm_keys().clone(), HashSet::from([1]));
        // A direct entry mutation does not invalidate the set: the point of the
        // cache is that the frame's 30 cover loads and three eviction passes
        // share one computation, not that every mutation is visible instantly.
        insert_loaded(&mut cache, 2, true, 20);
        assert_eq!(cache.warm_keys().clone(), HashSet::from([1]));
        // The next rendered frame recomputes it.
        cache.frame = cache.frame.wrapping_add(1);
        assert_eq!(cache.warm_keys().clone(), HashSet::from([2]));
    }

    #[test]
    fn settling_a_finished_decode_invalidates_the_warm_cache() {
        let mut cache = BoundedImageCache::new(8 * BYTES_PER_MIB);
        cache.set_warm_slots(1);
        insert_loading(&mut cache, 1, true);
        assert!(
            cache.warm_keys().is_empty(),
            "an in-flight decode is not a warm candidate"
        );
        cache.settle_loading();
        assert_eq!(
            cache.warm_keys().clone(),
            HashSet::from([1]),
            "a settled retained decode becomes a warm candidate"
        );
    }

    #[test]
    fn image_load_average_uses_the_recent_window() {
        let mut loads = LoadWindow::default();
        assert_eq!(loads.average_us(), 0);
        for _ in 0..10 {
            loads.push(2_000);
        }
        assert_eq!(loads.average_us(), 2_000);
        assert_eq!(loads.samples(), 10);

        // Push past the window: only the last 128 samples count (3..=130).
        for value in 1..=130 {
            loads.push(value * 1_000);
        }
        assert_eq!(loads.samples(), LOAD_SAMPLE_WINDOW);
        assert_eq!(loads.average_us(), 66_500);
    }

    #[test]
    fn empty_cache_reports_zero_usage() {
        let cache = BoundedImageCache::new(8 * BYTES_PER_MIB);
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.used_bytes(), 0);
        assert_eq!(cache.stats(), CacheStats::default());
        assert_eq!(cache.budget_bytes(), 8 * BYTES_PER_MIB);
    }
}
