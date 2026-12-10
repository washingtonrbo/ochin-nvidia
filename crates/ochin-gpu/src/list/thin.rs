//! List calls that only write down their arguments (`OCHIN_THIN=1`); what
//! they mean is worked out by threads of ours, beside the title's.
//!
//! Why: the title makes 45,000 to 60,000 list calls a frame. Each was
//! translated inside the call, 3.5 us of it, 160 to 190 ms of processor time a
//! frame on the title's five recording threads; its own code between the calls
//! is a tenth of that. Nothing else of the title's frame could go on
//! meanwhile: recording took 55 of 65 ms, and behind it the card stood idle
//! for half the frame (timeline waits-3). On the console such a call writes a
//! few words into the list's memory and the card reads them when the list
//! runs. So it is here now: a call appends its arguments (and copies of what
//! they point at) to a stream of words; threads of ours run the stream, call
//! by call and in order, through the list methods there were before, on a list
//! of ours ([`Recording::back`]) that the title never sees. They begin while
//! the title still records (every [`CHUNK`] words are handed over), several
//! lists at a time. A submission goes into the line of submissions
//! (`crate::queue::behind`) as it was made, by the recordings' names; the
//! thread that serves the line goes on with it when they are translated.
//!
//! What may be looked at later than before, and why that is all right: all
//! that the card of the console looks at when the list runs (descriptor heaps,
//! constants, upload memory, indirect arguments): it must stay as it is until
//! the list has run, and no fence behind the list is set before. What D3D12
//! reads at the call is copied at the call: the arrays and structures passed,
//! and the render target and depth views, whose slots may be written again
//! right after. Objects named (pipelines, resources) must live until the list
//! has run; a recording the title resets or releases without submitting it is
//! not run any further.

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::descriptor::RtvRecord;
use crate::draw::{IndexView, VertexView};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// Words after which a stream is handed to the translating threads.
const CHUNK: usize = 1024;
const SPLIT_MIN_CHUNKS: usize = 32;
const SPLIT_MAX_CHECKPOINT_WORDS: usize = 4096;

/// Parallel translation of eligible large closed graphics command lists
/// (`OCHIN_THIN_SPLIT=1`; ported from `VIctory-xmem #599`). Off by default.
fn split_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("OCHIN_THIN_SPLIT").is_some_and(|v| v == "1")
            && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
    })
}

fn split_census() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OCHIN_THIN_SPLIT_CENSUS").is_some_and(|v| v == "1"))
}

// graphics closed, compatible, large, large compatible queued, actually split
static SPLIT_CENSUS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Whether list calls are only written down (`OCHIN_THIN=1`; needs the line
/// of submissions, which it turns on).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        wanted() && crate::host::host().is_some() && crate::queue::line_on() && {
            start();
            true
        }
    })
}

/// How a list that binds a pipeline of the title's decoration bake is
/// translated (`OCHIN_THIN_BAKE`; 2 when unset): 0, by our threads like
/// any other, as before; 1, at the title's calls from that bind on, until it
/// binds another pipeline, once what was written of the list before is
/// translated; 2, as 1, and once all that any list handed over before is
/// translated as well.
///
/// Why: the pass ahead of a bake draw (`crate::draw` `State::early_textures`)
/// uploads into the bake's list every texture slot due at that moment, and a
/// slot that is not due any more was taken by a list recorded, and so
/// submitted, before. That holds when each call is translated at the call.
/// Translated later and several lists at a time, a list recorded after the
/// bake's (and submitted after it) could take a slot first: the bake then
/// sampled a texture whose upload had not run, blocks of coloured noise baked
/// into clothes for the whole scene (the opening of a new game: run
/// intro-s-fino against intro-s-grosso). A frame has a handful of bake draws.
fn in_order() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("OCHIN_THIN_BAKE").ok().as_deref().map(str::trim) {
        Some("0") => 0,
        Some("1") => 1,
        _ => 2,
    })
}

/// Whether a draw with `pipeline` bound is translated at the call
/// ([`in_order`]).
fn bakes(pipeline: This) -> bool {
    #[cfg(not(test))]
    let bakes = |p| crate::draw::bake_pipeline(p);
    #[cfg(test)]
    let bakes = |p| {
        let _ = crate::draw::bake_pipeline;
        p == tests::BAKE
    };
    in_order() > 0 && !pipeline.is_null() && bakes(pipeline)
}

/// Whether it is asked for.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OCHIN_THIN").is_some_and(|v| v == "1"))
}

/// What a title list keeps: the recording being written and the words of it
/// not handed over yet.
#[derive(Default)]
pub(super) struct Front {
    recording: Option<Arc<Recording>>,
    words: Vec<u64>,
    closed: bool,
    submitted: bool,
    /// Calls are translated here, at the call ([`in_order`]).
    here: bool,
    /// Where in `words` the call [`Self::put`] wrote last begins.
    last: Option<usize>,
    /// [`Order`]'s stamp of when the recording began (0: no order).
    began: u64,
    /// No piece of the recording was handed over yet.
    first: bool,
    /// The words not handed over yet hold the call that closes the list.
    closing: bool,
    /// The pipeline bound is one of the tree culling programs ([`TREE_CULLING`]).
    culling: bool,
    /// The recording holds a dispatch or indirect execution made with one
    /// bound: recordings begun after it is closed wait for it ([`Order`]).
    marked: bool,
    split: Option<SplitPlan>,
    later: Option<Arc<Recording>>,
    census_chunks: usize,
}

impl Drop for Front {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Front {
    /// Lets go of the recording there is: one never submitted is not run any
    /// further.
    fn leave(&mut self) {
        if let Some(recording) = self.recording.take()
            && !self.submitted
        {
            recording.abandoned.store(true, Release);
            if let Some(later) = &self.later {
                later.abandoned.store(true, Release);
            }
        }
        self.later = None;
        self.split = None;
        drop_untranslated_uploads(&self.words);
        self.words.clear();
        self.last = None;
    }

    /// Begins a recording, with `pipeline` bound.
    pub(super) fn begin(&mut self, kind: u32, pipeline: This) {
        self.leave();
        let recording = Arc::new(Recording::new(kind));
        {
            let mut live = held(&LIVE);
            if live.len() >= 256 && live.len().is_power_of_two() {
                live.retain(|r| r.strong_count() > 0);
            }
            live.push(Arc::downgrade(&recording));
        }
        self.recording = Some(recording);
        self.closed = false;
        self.submitted = false;
        self.here = false;
        self.began = if order_on() { held(&ORDER).stamp() } else { 0 };
        self.first = true;
        self.closing = false;
        self.culling = of_culling(pipeline);
        self.marked = false;
        self.census_chunks = 0;
        self.split = (kind == 0 && (split_on() || split_census())).then(SplitPlan::default);
        self.bound(bakes(pipeline));
        self.put(RESET, &[pipeline as u64]);
    }

    /// A pipeline is bound: whether one of the bake's ([`in_order`]). From
    /// one on calls are translated at the call, once what is due before is
    /// translated; from another one on they are written down again.
    fn bound(&mut self, bakes: bool) {
        if bakes == self.here || self.closed {
            return;
        }
        if !bakes {
            self.here = false;
            return;
        }
        self.split = None;
        let Some(recording) = self.recording.clone() else { return };
        self.hand_over();
        let began = std::time::Instant::now();
        if in_order() >= 2 {
            let live: Vec<Arc<Recording>> = held(&LIVE).iter().filter_map(std::sync::Weak::upgrade).collect();
            for other in live.iter().filter(|r| !Arc::ptr_eq(r, &recording)) {
                other.caught_up();
            }
        }
        recording.caught_up();
        STATS[5].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        self.here = true;
    }

    /// Translates what was written just now, here ([`Self::here`]).
    fn run_here(&mut self) {
        let Some(recording) = &self.recording else { return };
        let words = std::mem::take(&mut self.words);
        self.last = None;
        let draw = words.first().is_some_and(|&w| {
            let op = w & 0xffff;
            op == Plain::DRAW as u64 || op == Plain::DRAW_INDEXED as u64 || op == Plain::EXECUTE_INDIRECT as u64
        });
        STATS[4].fetch_add(u64::from(draw), Relaxed);
        recording.translate_one(words);
    }

    #[inline]
    fn put(&mut self, op: u64, args: &[u64]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        if coalesce() && repeats(&self.words, self.last, op, args) {
            REPEATS.fetch_add(1, Relaxed);
            return;
        }
        self.last = Some(self.words.len());
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    /// [`Self::put`] of some words and then the bytes of some things.
    fn put_with(&mut self, op: u64, args: &[u64], blobs: &[&[u8]]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        let at = self.words.len();
        self.last = None;
        self.words.push(0);
        self.words.extend_from_slice(args);
        for blob in blobs {
            let from = self.words.len();
            self.words.resize(from + blob.len().div_ceil(8), 0);
            // SAFETY: the words just made hold the bytes; plain data.
            unsafe {
                std::ptr::copy_nonoverlapping(blob.as_ptr(), self.words.as_mut_ptr().add(from).cast(), blob.len())
            };
        }
        let len = (self.words.len() - at - 1) as u64;
        self.words[at] = op | len << 16;
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    fn hand_over(&mut self) {
        let Some(recording) = &self.recording else { return };
        if self.words.is_empty() {
            return;
        }
        let fresh = held(&WORDS).pop().unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
        let words = std::mem::replace(&mut self.words, fresh);
        self.last = None;
        CHUNKS.fetch_add(1, Relaxed);
        if split_census() {
            self.census_chunks = self.census_chunks.saturating_add(1);
        }
        let checkpoint = if split_on() { self.split.as_ref().and_then(SplitPlan::checkpoint) } else { None };
        if self.split.as_mut().is_some_and(|plan| !plan.follow(&words)) {
            self.split = None;
        }
        let (first, closing) = (std::mem::take(&mut self.first), std::mem::take(&mut self.closing));
        let marks = if self.began == 0 {
            (0, 0)
        } else {
            (if first { self.began } else { 0 }, if closing && self.marked { held(&ORDER).closed() } else { 0 })
        };
        let number = older::handed();
        let schedule = {
            let mut inner = held(&recording.inner);
            inner.chunks.push_back(Chunk { words, checkpoint });
            inner.marks.push_back(marks);
            inner.numbers.push_back(number);
            inner.handed += 1;
            !std::mem::replace(&mut inner.scheduled, true)
        };
        if schedule {
            {
                let mut ready = held(&READY);
                ready.push_back(recording.clone());
                crate::timeline::point("recording queued", std::sync::Arc::as_ptr(recording) as u64);
            }
            WORK.notify_one();
        }
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closing = true;
        self.put(CLOSE, &[]);
        self.closed = true;
        self.hand_over();
        let compatible = self.split.take().is_some() && !self.marked && !self.here;
        if split_census()
            && let Some(recording) = &self.recording
            && recording.kind == 0
        {
            let inner = held(&recording.inner);
            let large = self.census_chunks >= SPLIT_MIN_CHUNKS;
            let queued = compatible
                && inner.scheduled
                && inner.waiters == 0
                && !inner.closed
                && inner.chunks.len() >= SPLIT_MIN_CHUNKS;
            for (counter, yes) in SPLIT_CENSUS.iter().zip([true, compatible, large, queued, false]) {
                if yes {
                    counter.fetch_add(1, Relaxed);
                }
            }
        }
        if compatible && split_on() {
            self.try_split_closed();
            if split_census() && self.later.is_some() {
                SPLIT_CENSUS[4].fetch_add(1, Relaxed);
            }
        }
    }

    /// Only split queued, complete recordings. No synchronous external call
    /// can observe a different back list; the submission preserves both parts.
    fn try_split_closed(&mut self) {
        let Some(recording) = &self.recording else { return };
        let later = {
            let mut inner = held(&recording.inner);
            if !inner.scheduled
                || inner.waiters > 0
                || inner.closed
                || inner.chunks.len() < SPLIT_MIN_CHUNKS
            {
                return;
            }
            let at = inner.chunks.len() / 2;
            if inner.chunks[at].checkpoint.is_none() {
                return;
            }
            let mut chunks = inner.chunks.split_off(at);
            let marks = inner.marks.split_off(at);
            let numbers = inner.numbers.split_off(at);
            let moved = chunks.len() as u64;
            let first = chunks.front_mut().expect("nonempty suffix");
            let mut prefix = first.checkpoint.take().expect("checkpoint");
            prefix.append(&mut first.words);
            first.words = prefix;
            // Every original word goes to exactly one worker. The prefix
            // consists exclusively of copied title state-setting calls.
            inner.chunks.push_back(Chunk { words: vec![CLOSE], checkpoint: None });
            inner.marks.push_back((0, 0));
            inner.numbers.push_back(None);
            inner.handed = inner.handed.saturating_sub(moved) + 1;
            let later = Arc::new(Recording::new(recording.kind));
            {
                let mut next = held(&later.inner);
                next.chunks = chunks;
                next.marks = marks;
                next.numbers = numbers;
                next.handed = moved;
                next.scheduled = true;
            }
            later
        };
        self.later = Some(later.clone());
        held(&READY).push_back(later);
        WORK.notify_one();
    }
}

/// A bounded checkpoint of the title state, not the host's caches or slots.
/// Full replacements supersede older calls; partial root/vertex writes retain
/// their order. The opt-in first stage refuses any unclassified operation.
#[derive(Default)]
struct SplitPlan {
    state: Vec<Vec<u64>>,
}

impl SplitPlan {
    fn checkpoint(&self) -> Option<Vec<u64>> {
        (!self.state.is_empty()).then(|| self.state.concat())
    }

    fn follow(&mut self, stream: &[u64]) -> bool {
        let mut i = 0;
        while i < stream.len() {
            let op = stream[i] & 0xffff;
            let len = (stream[i] >> 16) as usize;
            let Some(end) = i.checked_add(1).and_then(|i| i.checked_add(len)) else {
                return false;
            };
            let Some(words) = stream.get(i..end) else { return false };
            i = end;
            if op == RESET {
                if !self.state.is_empty() || len != 1 {
                    return false;
                }
                self.state.push(words.to_vec());
                continue;
            }
            // Only ordinary direct graphics draws and clears initially.
            // In particular, do not split uploads, indirect/compute, copies,
            // sync, waits or barriers whose translation has additional effects.
            if op == CLOSE
                || op == CLEAR_RTV
                || op == CLEAR_DSV
                || op == Plain::DRAW as u64
                || op == Plain::DRAW_INDEXED as u64
            {
                continue;
            }
            let replace = matches!(
                op,
                VIEWPORTS | SCISSORS | BLEND_FACTOR | HEAPS | INDEX_BUFFER | TARGETS
            ) || [
                Plain::SET_PIPELINE as u64,
                Plain::TOPOLOGY as u64,
                Plain::STENCIL_REF as u64,
                Plain::DEPTH_BOUNDS as u64,
            ]
            .contains(&op);
            let partial = matches!(op, COMPUTE_CONSTANTS | GRAPHICS_CONSTANTS | VERTEX_BUFFERS)
                || [
                    Plain::COMPUTE_TABLE as u64,
                    Plain::GRAPHICS_TABLE as u64,
                    Plain::COMPUTE_CONSTANT as u64,
                    Plain::GRAPHICS_CONSTANT as u64,
                    Plain::COMPUTE_VIEW as u64,
                    Plain::GRAPHICS_VIEW as u64,
                ]
                .contains(&op);
            if !replace && !partial {
                return false;
            }
            if replace {
                self.state.retain(|old| old[0] & 0xffff != op);
            }
            self.state.push(words.to_vec());
            if self.state.iter().map(Vec::len).sum::<usize>() > SPLIT_MAX_CHECKPOINT_WORDS {
                return false;
            }
        }
        true
    }
}

struct Chunk {
    words: Vec<u64>,
    checkpoint: Option<Vec<u64>>,
}

/// Whether the lists the title records after a tree culling list wait for
/// it (`OCHIN_THIN_ORDER`, on unless `0`; ported from `ReVIctory #42`).
fn order_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OCHIN_THIN_ORDER").is_none_or(|v| v != "0"))
}

/// The tree culling programs, by shader hash.
const TREE_CULLING: [&str; 3] = ["55679a0547649d0b", "89d08e561897d4e5", "f8f50ab85e7b10bb"];

fn of_culling(pipeline: This) -> bool {
    order_on() && crate::pipeline::has_shader(pipeline, &TREE_CULLING)
}

mod older {
    use super::*;
    use std::collections::BTreeSet;

    static HANDED: AtomicU64 = AtomicU64::new(0);
    static WAITING: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
    static MOVED: Condvar = Condvar::new();
    static SLEEPING: AtomicU64 = AtomicU64::new(0);
    static STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    const MOST: std::time::Duration = std::time::Duration::from_millis(20);

    pub(super) fn handed() -> Option<u64> {
        if !order_on() {
            return None;
        }
        let mut waiting = held(&WAITING);
        let number = HANDED.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        waiting.insert(number);
        Some(number)
    }

    pub(super) fn translated(number: u64) {
        let mut waiting = held(&WAITING);
        let oldest = waiting.first() == Some(&number);
        waiting.remove(&number);
        if oldest && SLEEPING.load(Relaxed) != 0 {
            MOVED.notify_all();
        }
    }

    #[inline]
    pub(super) fn at_call(front: &mut Front) {
        if front.culling {
            front.marked = true;
            front.put(OLDER, &[HANDED.load(Acquire)]);
        }
    }

    pub(super) fn at_translation(before: u64) {
        STATS[0].fetch_add(1, Relaxed);
        let older = |w: &mut BTreeSet<u64>| w.first().is_some_and(|&oldest| oldest <= before);
        let mut waiting = held(&WAITING);
        if !older(&mut waiting) {
            return;
        }
        let began = std::time::Instant::now();
        SLEEPING.fetch_add(1, Relaxed);
        let (waiting, result) = MOVED.wait_timeout_while(waiting, MOST, older).unwrap_or_else(|e| e.into_inner());
        SLEEPING.fetch_sub(1, Relaxed);
        drop(waiting);
        if result.timed_out() {
            STATS[2].fetch_add(1, Relaxed);
        }
        STATS[1].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }

    pub(super) fn line(frames: f64) {
        let [calls, micros, gave_up] = STATS.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames);
        tracing::info!(
            "tree culling calls per frame (OCHIN_THIN_ORDER): {calls:.1}; the translating threads waited {:.2} ms for older streams; {gave_up:.2} waits gave up after 20 ms",
            micros / 1000.0
        );
    }
}

struct Order<T> {
    last: u64,
    pending: std::collections::BTreeSet<u64>,
    held: Vec<(u64, T)>,
}

impl<T> Order<T> {
    const fn new() -> Self {
        Order { last: 0, pending: std::collections::BTreeSet::new(), held: Vec::new() }
    }

    fn stamp(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn closed(&mut self) -> u64 {
        let at = self.stamp();
        self.pending.insert(at);
        at
    }

    fn may_run(&self, began: u64) -> bool {
        self.pending.first().is_none_or(|&closed| closed >= began)
    }

    fn hold(&mut self, began: u64, what: T) {
        self.held.push((began, what));
    }

    fn finished(&mut self, closed: u64) -> Vec<T> {
        self.pending.remove(&closed);
        if self.held.is_empty() {
            return Vec::new();
        }
        let first = self.pending.first().copied().unwrap_or(u64::MAX);
        let mut free = Vec::new();
        let mut i = 0;
        while i < self.held.len() {
            if self.held[i].0 <= first {
                free.push(self.held.swap_remove(i));
            } else {
                i += 1;
            }
        }
        free.sort_by_key(|f| f.0);
        free.into_iter().map(|f| f.1).collect()
    }
}

static ORDER: Mutex<Order<Arc<Recording>>> = Mutex::new(Order::new());
static ORDER_HELD: AtomicU64 = AtomicU64::new(0);

fn order_finished(closed: u64) {
    let free = held(&ORDER).finished(closed);
    if free.is_empty() {
        return;
    }
    let several = free.len() > 1;
    {
        let mut ready = held(&READY);
        for r in free.into_iter().rev() {
            ready.push_front(r);
        }
    }
    if several {
        WORK.notify_all();
    } else {
        WORK.notify_one();
    }
}

/// Streams' memory to use again.
static WORDS: Mutex<Vec<Vec<u64>>> = Mutex::new(Vec::new());
/// Recordings with words to translate.
static READY: Mutex<VecDeque<Arc<Recording>>> = Mutex::new(VecDeque::new());
static WORK: Condvar = Condvar::new();
/// The recordings begun, for [`Front::bound`] (some are gone).
static LIVE: Mutex<Vec<std::sync::Weak<Recording>>> = Mutex::new(Vec::new());
/// Lists of ours nobody uses, closed.
static BACKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Since the last line of the log: streams handed over; calls translated and
/// the microseconds that took (all threads), recordings translated, and
/// recordings let go of in the middle; draws of the bake translated at the
/// call ([`in_order`]) and the microseconds the title waited before them.
static CHUNKS: AtomicU64 = AtomicU64::new(0);
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One recording of a title list: what was written of it and not translated
/// yet, and the list of ours it goes to.
pub(crate) struct Recording {
    /// When the title last submitted it (`crate::heap_twin::stamp`; 0
    /// without the twin).
    pub(crate) twin_seq: AtomicU64,
    kind: u32,
    inner: Mutex<Inner>,
    /// Translated to its end.
    done: AtomicBool,
    moved: Condvar,
    abandoned: AtomicBool,
}

#[derive(Default)]
struct Inner {
    chunks: VecDeque<Chunk>,
    /// For each of `chunks`: `(ask, tell)` stamps for [`Order`].
    marks: VecDeque<(u64, u64)>,
    /// For each of `chunks`: its stream number for [`older`].
    numbers: VecDeque<Option<u64>>,
    /// Streams translated (commands may name places in them until the end).
    kept: Vec<Vec<u64>>,
    query_objects: std::collections::HashMap<usize, crate::query::Reference>,
    /// It is among [`READY`] or being translated.
    scheduled: bool,
    /// The list of ours (0: none yet).
    back: usize,
    /// That list was closed by the stream.
    closed: bool,
    /// Streams handed over, and of them translated (in order).
    handed: u64,
    translated: u64,
    /// Threads waiting in [`Recording::caught_up`].
    waiters: u32,
    /// Microseconds of translation so far.
    #[cfg(feature = "diagnostics")]
    us: u64,
}

impl Recording {
    fn new(kind: u32) -> Self {
        Recording {
            twin_seq: AtomicU64::new(0),
            kind,
            inner: Mutex::default(),
            done: AtomicBool::new(false),
            moved: Condvar::new(),
            abandoned: AtomicBool::new(false),
        }
    }

    pub(crate) fn done(&self) -> bool {
        self.done.load(Acquire)
    }

    /// Waits until it is translated.
    pub(crate) fn wait(&self) {
        let mut inner = held(&self.inner);
        while !self.done() {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The list of ours it went to (null: it was never begun).
    pub(crate) fn back(&self) -> This {
        held(&self.inner).back as This
    }

    /// Returns the closed backing `List` shell to [`BACKS`] immediately after
    /// `detach` / `detach_parts` has extracted its `HostList`, avoiding keeping
    /// hundreds of idle backing `HostList`s pinned until the title resets the
    /// front list frames later.
    pub(crate) fn return_back(&self) {
        let back = {
            let mut inner = held(&self.inner);
            if !inner.closed || inner.back == 0 {
                return;
            }
            std::mem::replace(&mut inner.back, 0)
        };
        recycle_back(back);
    }

    /// Translates what there is.
    fn run(self: &Arc<Self>) {
        loop {
            let (chunk, back, tell, number) = {
                let mut inner = held(&self.inner);
                if let Some(&(ask, _)) = inner.marks.front()
                    && ask != 0
                {
                    let mut order = held(&ORDER);
                    if !order.may_run(ask) {
                        order.hold(ask, self.clone());
                        ORDER_HELD.fetch_add(1, Relaxed);
                        return;
                    }
                }
                let Some(chunk) = inner.chunks.pop_front() else {
                    inner.scheduled = false;
                    return;
                };
                let (_, tell) = inner.marks.pop_front().unwrap_or_default();
                let number = inner.numbers.pop_front().flatten();
                if inner.back == 0 {
                    inner.back = back_list(self.kind) as usize;
                }
                (chunk.words, inner.back as This, tell, number)
            };
            let closed = self.translate_on(back, &chunk);
            if let Some(number) = number {
                older::translated(number);
            }
            if tell != 0 {
                order_finished(tell);
            }
            self.translated(chunk, closed, true);
        }
    }

    /// Waits until all that was handed over of it by now is translated.
    fn caught_up(&self) {
        let mut inner = held(&self.inner);
        let target = inner.handed;
        inner.waiters += 1;
        while inner.translated < target {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        inner.waiters -= 1;
    }

    /// Translates `words` here: nothing of it is handed over nor being
    /// translated elsewhere ([`Front::here`]).
    fn translate_one(&self, words: Vec<u64>) {
        let back = {
            let mut inner = held(&self.inner);
            if inner.back == 0 {
                inner.back = back_list(self.kind) as usize;
            }
            inner.back as This
        };
        let closed = self.translate_on(back, &words);
        self.translated(words, closed, false);
    }

    /// [`translate`] of a stream, counted; whether it closed the list.
    fn translate_on(&self, back: This, stream: &[u64]) -> bool {
        let began = std::time::Instant::now();
        let span = crate::timeline::span("translate list chunk");
        #[cfg(not(test))]
        let (calls, closed) = {
            #[cfg(windows)]
            let _counts = super::CountBatch::begin();
            translate(back, stream, || self.abandoned.load(Acquire))
        };
        #[cfg(test)]
        let (calls, closed) = tests::translate(back, stream);
        span.end();
        let us = began.elapsed().as_micros() as u64;
        STATS[0].fetch_add(calls, Relaxed);
        STATS[1].fetch_add(us, Relaxed);
        #[cfg(feature = "diagnostics")]
        if repeat::on() {
            held(&self.inner).us += us;
        }
        closed
    }

    /// A stream is translated (`handed`: one that was handed over).
    fn translated(&self, chunk: Vec<u64>, closed: bool, handed: bool) {
        let mut inner = held(&self.inner);
        inner.kept.push(chunk);
        if handed {
            inner.translated += 1;
            if inner.waiters > 0 {
                self.moved.notify_all();
            }
        }
        if closed {
            inner.closed = true;
            let kept = std::mem::take(&mut inner.kept);
            crate::timeline::point("recording closed", std::ptr::from_ref(self) as u64);
            #[cfg(feature = "diagnostics")]
            let us = std::mem::take(&mut inner.us);
            self.done.store(true, Release);
            self.moved.notify_all();
            drop(inner);
            #[cfg(feature = "diagnostics")]
            if repeat::on() {
                repeat::closed(&kept, us);
            }
            give_back(kept);
            STATS[2].fetch_add(1, Relaxed);
            // (Not in the tests, which have no line.)
            #[cfg(test)]
            let _ = crate::queue::line_moved;
            #[cfg(not(test))]
            crate::queue::line_moved();
        }
    }
}

/// Maximum idle closed backing lists retained in [`BACKS`].
const BACKS_CAP: usize = 512;

/// Reclaims an overflow backing `List` shell (`refs == 0`, allocated via
/// `Box::into_raw` in [`back_list`]), returning any warm `HostList`s to
/// `list::IDLE` before dropping the `Box<List>`.
///
/// # Safety
/// `back` must be a valid pointer previously returned by `Box::into_raw` on a
/// `Box<List>` with unique ownership (never exposed to the title).
unsafe fn reclaim_back(back: usize) {
    // `back_list()` constructs `List` via `Box::into_raw` (leaving COM `refs == 0`),
    // so `object::release_boxed` would underflow-bail and permanently leak the
    // `Box<List>` + `HostList` + VRAM buffers.
    let mut boxed = unsafe { Box::from_raw(back as *mut List) };
    #[cfg(windows)]
    {
        if let Some(host) = boxed.host.take() {
            super::return_idle_host(host);
        }
        for part in std::mem::take(&mut boxed.earlier) {
            super::return_idle_host(part.host);
        }
    }
    drop(boxed);
}

/// Returns a closed backing `List` shell to [`BACKS`], or reclaims it directly
/// when [`BACKS`] is at [`BACKS_CAP`].
fn recycle_back(back: usize) {
    let mut backs = held(&BACKS);
    if backs.len() < BACKS_CAP {
        backs.push(back);
        return;
    }
    drop(backs);
    // SAFETY: `back` came from `back_list()` via `Box::into_raw` and is uniquely owned here.
    #[cfg(not(test))]
    unsafe {
        reclaim_back(back);
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        for (_, tell) in inner.marks.drain(..) {
            if tell != 0 {
                order_finished(tell);
            }
        }
        for number in inner.numbers.drain(..).flatten() {
            older::translated(number);
        }
        for chunk in &inner.chunks {
            drop_untranslated_uploads(&chunk.words);
        }
        give_back(
            inner
                .chunks
                .drain(..)
                .map(|chunk| chunk.words)
                .chain(std::mem::take(&mut inner.kept))
                .collect(),
        );
        if inner.back != 0 {
            if !inner.closed {
                // Left in the middle.
                STATS[3].fetch_add(1, Relaxed);
                super::close(inner.back as This);
            }
            let back = std::mem::replace(&mut inner.back, 0);
            recycle_back(back);
        }
    }
}

/// Drops any untranslated boxed `UPLOAD` or `EXTERNAL` ops in an abandoned or
/// reset chunk so their arena slots and boxed payloads return immediately
/// instead of leaking.
fn drop_untranslated_uploads(stream: &[u64]) {
    let mut i = 0;
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        if len >= 1 && i + 1 < stream.len() {
            if op == UPLOAD {
                // SAFETY: boxed by `allocate_upload` and never consumed by `translate`.
                drop(unsafe { Box::from_raw(stream[i + 1] as *mut Upload) });
            } else if op == EXTERNAL {
                // SAFETY: boxed by `put_external` and never consumed by `translate`.
                drop(unsafe { Box::from_raw(stream[i + 1] as *mut super::External) });
            }
        }
        i += 1 + len;
    }
}

fn give_back(streams: Vec<Vec<u64>>) {
    if streams.is_empty() {
        return;
    }
    let mut words = held(&WORDS);
    for mut s in streams {
        if words.len() < 1024 && s.capacity() <= 16 * CHUNK {
            s.clear();
            words.push(s);
        }
    }
}

/// A list of ours, closed (in the tests: none).
#[cfg(test)]
fn back_list(_kind: u32) -> This {
    std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast()
}

/// A list of ours, closed.
#[cfg(not(test))]
fn back_list(kind: u32) -> This {
    if let Some(back) = held(&BACKS).pop() {
        // SAFETY: a list of ours nobody uses.
        unsafe { (*(back as *mut List)).kind = kind };
        return back as This;
    }
    let list: This = Box::into_raw(super::boxed(kind, std::ptr::null(), false)).cast_const().cast();
    super::close(list);
    list
}

fn start() {
    // Default workers at three quarters of the logical processors (2..=16):
    // the submitting thread waits on these, and idle cores do not help it.
    let default_threads = std::thread::available_parallelism()
        .map(|n| (n.get() * 3 / 4).clamp(2, 16))
        .unwrap_or(4);
    let threads = std::env::var("OCHIN_THIN_THREADS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default_threads)
        .clamp(1, 32);
    for i in 0..threads {
        let worker = move || {
            crate::cores::keep_list_worker("darner-list");
            crate::queue::no_drain_here();
            loop {
                let recording = {
                    let mut ready = held(&READY);
                    loop {
                        match ready.pop_front() {
                            Some(r) => break r,
                            None => ready = WORK.wait(ready).unwrap_or_else(|e| e.into_inner()),
                        }
                    }
                };
                crate::timeline::point("recording dequeued", std::sync::Arc::as_ptr(&recording) as u64);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recording.run())).is_err() {
                    crate::host::fail(format_args!("a thread that translates lists panicked"));
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name(format!("darner-list-{i}")).spawn(worker) {
            tracing::warn!(error = %e, "a thread less to translate lists");
        }
    }
    tracing::info!(threads, "list calls are written down and translated by threads of ours (OCHIN_THIN=1)");
    tracing::info!(
        on = order_on(),
        "a list is not translated before a tree culling list the title closed before it began it (OCHIN_THIN_ORDER=0: as their words come)"
    );
}

/// The recordings of submitted lists, in order (one that was not begun is left
/// out).
pub(crate) fn submitted(lists: &[This]) -> Arc<[Arc<Recording>]> {
    let seq = crate::heap_twin::stamp();
    let mut out = Vec::new();
    for &l in lists {
        if l.is_null() {
            continue;
        }
        // SAFETY: the title passes its lists, which nobody records into now.
        let front = unsafe { &mut (*l.cast_mut().cast::<List>()).thin };
        front.close();
        front.submitted = true;
        for recording in front.recording.iter().chain(front.later.iter()) {
            if seq != 0 {
                recording.twin_seq.store(seq, std::sync::atomic::Ordering::SeqCst);
            }
            out.push(recording.clone());
        }
    }
    out.into()
}

/// For the frame-rate line.
pub(crate) fn line(frames: f64) {
    if !wanted() || !on() {
        return;
    }
    if split_census() {
        let c = SPLIT_CENSUS.each_ref().map(|n| n.swap(0, Relaxed));
        tracing::info!(
            closed = c[0],
            compatible = c[1],
            large = c[2],
            eligible_queued = c[3],
            split = c[4],
            frames,
            "thin split census: actual closed graphics lists since last frame line"
        );
    }
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
    if order_on() {
        older::line(frames);
        let (waiting, pending) = {
            let order = held(&ORDER);
            (order.held.len(), order.pending.len())
        };
        tracing::info!(
            "lists held back for a tree culling list recorded before them (OCHIN_THIN_ORDER): {:.1} a frame; held back now {}, culling lists closed and not translated yet {}",
            ORDER_HELD.swap(0, Relaxed) as f64 / frames,
            waiting,
            pending
        );
    }
    tracing::info!(
        "list calls translated by threads of ours per frame (OCHIN_THIN): {:.0} in {:.1} ms (all threads), {:.1} lists, {:.1} pieces; left in the middle {:.2}; bake draws translated at the call {:.2} ({:.0} since the last line), the title waited {:.2} ms a frame before them (OCHIN_THIN_BAKE={}); repeated state calls left out {:.0}",
        s[0],
        s[1] / 1000.0,
        s[2],
        CHUNKS.swap(0, Relaxed) as f64 / frames,
        s[3],
        s[4],
        s[4] * frames,
        s[5] / 1000.0,
        in_order(),
        REPEATS.swap(0, Relaxed) as f64 / frames
    );
    #[cfg(feature = "diagnostics")]
    if repeat::on() {
        repeat::line(frames);
    }
}

#[inline]
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// An argument as a word.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
}
macro_rules! words {
    ($($t:ty),*) => { $(impl Word for $t {
        #[inline]
        fn word(self) -> u64 { self as u64 }
        #[inline]
        fn unword(w: u64) -> Self { w as $t }
    })* };
}
words!(u8, u32, i32, u64, This);
impl Word for f32 {
    #[inline]
    fn word(self) -> u64 {
        u64::from(self.to_bits())
    }
    #[inline]
    fn unword(w: u64) -> Self {
        f32::from_bits(w as u32)
    }
}

/// Whether a state call written again right after itself is left out of the
/// stream (`OCHIN_THIN_COALESCE=1`, off by default).
fn coalesce() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OCHIN_THIN_COALESCE").is_some_and(|v| v == "1"))
}

/// Calls left out as repeats since the last line of the log.
static REPEATS: AtomicU64 = AtomicU64::new(0);

/// Whether the call `op` with `args` is the one that begins at `last` in
/// `words` once more, with nothing written since, and run twice in a row it
/// does what it does run once: true of the plain ops up to `SET_PIPELINE`
/// (root arguments, the pipeline, topology, stencil reference, depth
/// bounds). Draws, dispatches, copies, writes and waits behind them do their
/// work each time and are never left out.
fn repeats(words: &[u64], last: Option<usize>, op: u64, args: &[u64]) -> bool {
    op <= Plain::SET_PIPELINE as u64
        && last.is_some_and(|at| {
            words.len() == at + 1 + args.len()
                && words[at] == op | (args.len() as u64) << 16
                && words[at + 1..] == *args
        })
}

/// The methods whose arguments are all plain values: the one the title calls,
/// and the call made of it later.
macro_rules! plain {
    ($($op:ident $name:ident = $was:path, ($($a:ident: $t:ty),*);)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[repr(u64)]
        enum Plain { $($op),* , END }
        $(pub(super) extern "system" fn $name(this: This $(, $a: $t)*) {
            front(this).put(Plain::$op as u64, &[$(Word::word($a)),*]);
        })*
        /// Whether `op` was one of them; done on `list`.
        #[inline]
        fn run_plain(op: u64, list: This, w: &[u64]) -> bool {
            match op {
                $(n if n == Plain::$op as u64 => {
                    let mut words = w.iter();
                    $(let $a: $t = Word::unword(words.next().copied().unwrap_or(0));)*
                    let _ = words;
                    $was(list $(, $a)*);
                })*
                _ => return false,
            }
            true
        }
    };
}

plain! {
    TOPOLOGY topology = state::topology, (v: u32);
    STENCIL_REF stencil_ref = state::stencil_ref, (v: u32);
    DEPTH_BOUNDS depth_bounds = state::depth_bounds, (min: f32, max: f32);
    COMPUTE_TABLE compute_table = state::compute_table, (slot: u32, handle: u64);
    GRAPHICS_TABLE graphics_table = state::graphics_table, (slot: u32, handle: u64);
    COMPUTE_CONSTANT compute_constant = state::compute_constant, (slot: u32, value: u32, offset: u32);
    GRAPHICS_CONSTANT graphics_constant = state::graphics_constant, (slot: u32, value: u32, offset: u32);
    COMPUTE_VIEW compute_view = state::compute_view, (slot: u32, address: u64);
    GRAPHICS_VIEW graphics_view = state::graphics_view, (slot: u32, address: u64);
    SET_PIPELINE put_pipeline = super::set_pipeline, (pipeline: This);
    CLEAR_STATE put_clear_state = super::clear_state, (pipeline: This);
    DRAW draw = state::draw, (vertices: u32, instances: u32, first: u32, first_instance: u32);
    DRAW_INDEXED draw_indexed = state::draw_indexed, (indices: u32, instances: u32, first: u32, base: i32, first_instance: u32);
    DISPATCH dispatch = state::dispatch, (x: u32, y: u32, z: u32);
    DISPATCH_X dispatch_x = super::dispatch_x, (x: u32, y: u32, z: u32, flags: u32);
    DISPATCH_MESH dispatch_mesh = state::dispatch_mesh, (x: u32, y: u32, z: u32);
    DISPATCH_MESH_X dispatch_mesh_x = state::dispatch_mesh_x, (x: u32, flags: u64, indirect: u64, payload: u64);
    COPY_BUFFER copy_buffer_region = super::copy_buffer_region, (dst: This, dst_offset: u64, src: This, src_offset: u64, len: u64);
    COPY_RESOURCE copy_resource = super::copy_resource, (dst: This, src: This);
    COPY_RESOURCE_X copy_resource_x = super::copy_resource_x, (dst: This, src: This, flags: u32);
    COPY_MEMORY copy_memory = super::copy_memory, (dst: u64, src: u64, len: u64, flags: u32);
    RESOLVE resolve = super::resolve, (dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32);
    EXECUTE_INDIRECT execute_indirect = super::execute_indirect, (signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64);
    WRITE32 write32 = super::write32, (address: u64, value: u32, flush: u32, flags: u32);
    WRITE64 write64 = super::write64, (address: u64, value: u64, flush: u32, flags: u32);
    WAIT_VALUE wait_value = super::wait_value, (address: u64, comparison: u32, reference: u64);
    WAIT_VALUE64 wait_value64 = super::wait_value64, (address: u64, comparison: u32, reference: u64);
    SYNC sync = super::sync, (flags: u32, control: u32, address: u64, size: u64);
    SAMPLE_MASK sample_mask = super::sample_mask_x, (mask: u64);
    BEGIN_QUERY record_begin_query = super::begin_query, (heap: This, kind: u32, index: u32);
    END_QUERY record_end_query = super::end_query, (heap: This, kind: u32, index: u32);
    RESOLVE_QUERIES record_resolve_queries = super::resolve_queries, (heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64);
}

fn hold_query_objects(this: This, heap: This, kind: u32, buffer: This) {
    if kind > 1 || !crate::query::enabled() {
        return;
    }
    if let Some(recording) = &front(this).recording {
        let mut inner = held(&recording.inner);
        if !heap.is_null() {
            inner.query_objects.entry(heap as usize).or_insert_with(|| crate::query::Reference::heap(heap));
        }
        if !buffer.is_null() {
            inner.query_objects.entry(buffer as usize).or_insert_with(|| crate::query::Reference::buffer(buffer));
        }
    }
}

extern "system" fn begin_query(this: This, heap: This, kind: u32, index: u32) {
    hold_query_objects(this, heap, kind, std::ptr::null());
    record_begin_query(this, heap, kind, index);
}

extern "system" fn end_query(this: This, heap: This, kind: u32, index: u32) {
    hold_query_objects(this, heap, kind, std::ptr::null());
    record_end_query(this, heap, kind, index);
}

extern "system" fn resolve_queries(this: This, heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64) {
    hold_query_objects(this, heap, kind, buffer);
    record_resolve_queries(this, heap, kind, first, count, buffer, offset);
}

const fn after(n: u64) -> u64 {
    Plain::END as u64 + n
}
const RESET: u64 = after(0);
const CLOSE: u64 = after(1);
const UPLOAD: u64 = after(2);
const BARRIER: u64 = after(3);
const BARRIER_GROUPS: u64 = after(4);
const VIEWPORTS: u64 = after(5);
const SCISSORS: u64 = after(6);
const BLEND_FACTOR: u64 = after(7);
const HEAPS: u64 = after(8);
const COMPUTE_CONSTANTS: u64 = after(9);
const GRAPHICS_CONSTANTS: u64 = after(10);
const INDEX_BUFFER: u64 = after(11);
const VERTEX_BUFFERS: u64 = after(12);
const TARGETS: u64 = after(13);
const CLEAR_RTV: u64 = after(14);
const CLEAR_DSV: u64 = after(15);
const COPY_TEXTURE: u64 = after(16);
/// Work of ours (`super::external`), boxed.
const EXTERNAL: u64 = after(17);
/// Wait for older streams before a tree-culling dispatch (`OCHIN_THIN_ORDER`).
const OLDER: u64 = after(18);
/// `RSSetShadingRate` with value-copied `(base, combiners)` word.
const SHADING_RATE: u64 = after(19);

/// Writes down work of ours at this place of a title list's stream
/// ([`super::external`]); gives it back if the list is not written down.
pub(super) fn put_external(this: This, work: super::External) -> Result<(), super::External> {
    if !wanted() || !on() {
        return Err(work);
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return Err(work);
    }
    front.put(EXTERNAL, &[Box::into_raw(Box::new(work)) as u64]);
    Ok(())
}

/// The bytes of `count` things at `items` (none if null).
fn bytes_of<'a, T>(items: *const T, count: usize) -> &'a [u8] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the title passes `count` items.
    unsafe { std::slice::from_raw_parts(items.cast(), count * size_of::<T>()) }
}

/// Where the things are in a stream (null for none).
fn at<T>(w: &[u64], from: usize, count: usize) -> *const T {
    if count == 0 || from >= w.len() { std::ptr::null() } else { w[from..].as_ptr().cast() }
}

/// [`at`] where an empty array is not null.
fn at_or<T>(w: &[u64], from: usize) -> *const T {
    // SAFETY: at most one past the end.
    unsafe { w.as_ptr().add(from.min(w.len())).cast() }
}

/// A view's record as it is now (zeros for no view), so that its slot may be
/// written again: the copy stands for the handle.
fn record(handle: u64) -> [u64; RECORD] {
    let mut words = [0u64; RECORD];
    if handle != 0 {
        // SAFETY: a descriptor slot the title passes (they are larger).
        unsafe {
            std::ptr::copy_nonoverlapping(handle as *const u8, words.as_mut_ptr().cast(), size_of::<RtvRecord>())
        };
    }
    words
}
const RECORD: usize = size_of::<RtvRecord>().div_ceil(8);

extern "system" fn set_pipeline(this: This, pipeline: This) {
    let f = front(this);
    f.culling = of_culling(pipeline);
    // Before it is written down: the bind is the first call translated at
    // the call, or the first written down again ([`in_order`]).
    f.bound(bakes(pipeline));
    put_pipeline(this, pipeline);
}
pub(super) extern "system" fn clear_state(this: This, pipeline: This) {
    let f = front(this);
    f.culling = of_culling(pipeline);
    f.bound(bakes(pipeline));
    put_clear_state(this, pipeline);
}
extern "system" fn dispatch_noted(this: This, x: u32, y: u32, z: u32) {
    older::at_call(front(this));
    dispatch(this, x, y, z);
}
extern "system" fn dispatch_x_noted(this: This, x: u32, y: u32, z: u32, flags: u32) {
    older::at_call(front(this));
    dispatch_x(this, x, y, z, flags);
}
extern "system" fn execute_indirect_noted(
    this: This,
    signature: This,
    max: u32,
    arguments: This,
    offset: u64,
    count: This,
    count_offset: u64,
) {
    older::at_call(front(this));
    execute_indirect(this, signature, max, arguments, offset, count, count_offset);
}
extern "system" fn list_close(this: This) -> HRESULT {
    front(this).close();
    S_OK
}
extern "system" fn list_reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes one of our lists.
    let kind = unsafe { (*this.cast::<List>()).kind };
    front(this).begin(kind, pipeline);
    S_OK
}
extern "system" fn list_reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    list_reset(this, allocator, pipeline)
}
extern "system" fn allocate_upload(this: This, size: u64, alignment: u64) -> *mut u8 {
    let align = usize::try_from(alignment).unwrap_or(0).max(16);
    let Some(len) = usize::try_from(size).ok().and_then(|s| s.checked_add(align)) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return std::ptr::null_mut();
    }
    let Some(mut block) = Upload::new(len) else {
        return std::ptr::null_mut();
    };
    let start = block.start();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let place = unsafe { start.add(start.align_offset(align)) };
    front.put(UPLOAD, &[Box::into_raw(Box::new(block)) as u64]);
    place
}
extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    if !barriers.is_null() {
        front(this).put_with(BARRIER, &[u64::from(count)], &[bytes_of(barriers, count as usize)]);
    }
    0
}
extern "system" fn barrier_groups(this: This, count: u32, groups: *const u8) {
    if count > 0 && crate::host::place::narrow_groups() {
        match super::pack_barrier_groups(count, groups) {
            super::PackedGroups::Skip => {
                crate::host::place::NARROW_STATS[1].fetch_add(1, Relaxed);
                // Keep a zero-item marker so replay still invokes `state.synced()`.
                front(this).put(BARRIER_GROUPS, &[1u64 << 63]);
                return;
            }
            super::PackedGroups::Narrow(items) => {
                front(this).put_with(
                    BARRIER_GROUPS,
                    &[u64::from(items.len() as u32) | (1u64 << 63)],
                    &[bytes_of(items.as_ptr(), items.len())],
                );
                return;
            }
            super::PackedGroups::Global => {}
        }
    }
    front(this).put(BARRIER_GROUPS, &[u64::from(count)]);
}
extern "system" fn viewports(this: This, count: u32, items: *const D3D12_VIEWPORT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(VIEWPORTS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn scissors(this: This, count: u32, items: *const RECT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(SCISSORS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    let given = !factor.is_null();
    front(this).put_with(BLEND_FACTOR, &[u64::from(given)], &[bytes_of(factor, usize::from(given))]);
}
extern "system" fn heaps(this: This, count: u32, items: *const This) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(HEAPS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
fn constants(this: This, op: u64, slot: u32, count: u32, values: *const u32, offset: u32) {
    let count = if values.is_null() { 0 } else { count };
    front(this).put_with(
        op,
        &[u64::from(slot) | u64::from(offset) << 32, u64::from(count)],
        &[bytes_of(values, count as usize)],
    );
}
extern "system" fn compute_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, COMPUTE_CONSTANTS, slot, count, values, offset);
}
extern "system" fn graphics_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, GRAPHICS_CONSTANTS, slot, count, values, offset);
}
extern "system" fn index_buffer(this: This, view: *const IndexView) {
    let given = !view.is_null();
    front(this).put_with(INDEX_BUFFER, &[u64::from(given)], &[bytes_of(view, usize::from(given))]);
}
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const VertexView) {
    let given = !views.is_null();
    front(this).put_with(
        VERTEX_BUFFERS,
        &[u64::from(start) | u64::from(count) << 32, u64::from(given)],
        &[bytes_of(views, count as usize)],
    );
}
extern "system" fn targets(this: This, count: u32, handles: *const u64, one_range: i32, depth: *const u64) {
    let count = if handles.is_null() { 0 } else { (count as usize).min(8) };
    // SAFETY: the title passes a handle or null.
    let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
    let mut records = [0u64; RECORD * 9];
    let mut present = 0u64;
    for i in 0..count {
        // SAFETY: the title passes `count` handles, or the first of a range
        // of views of 128 bytes.
        let handle = unsafe { if one_range != 0 { *handles + 128 * i as u64 } else { *handles.add(i) } };
        present |= u64::from(handle != 0) << i;
        records[i * RECORD..(i + 1) * RECORD].copy_from_slice(&record(handle));
    }
    records[count * RECORD..(count + 1) * RECORD].copy_from_slice(&record(depth));
    let records = &records[..(count + 1) * RECORD];
    front(this).put_with(
        TARGETS,
        &[count as u64, present, u64::from(depth != 0)],
        &[bytes_of(records.as_ptr(), records.len())],
    );
}
extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const Rect) {
    if handle == 0 || color.is_null() {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_RTV,
        &[u64::from(count)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(color, 1), bytes_of(rects, count as usize)],
    );
}
extern "system" fn clear_dsv(
    this: This,
    handle: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const Rect,
) {
    if handle == 0 || flags & 3 == 0 {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_DSV,
        &[u64::from(count), u64::from(flags) | u64::from(stencil) << 32, Word::word(depth)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(rects, count as usize)],
    );
}
extern "system" fn copy_texture_region(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let boxed = !source_box.is_null();
    front(this).put_with(
        COPY_TEXTURE,
        &[u64::from(x) | u64::from(y) << 32, u64::from(z) | u64::from(boxed) << 32],
        &[bytes_of(dst, 1), bytes_of(src, 1), bytes_of(source_box, usize::from(boxed))],
    );
}
#[allow(clippy::too_many_arguments)] // the method's own arguments
extern "system" fn copy_texture_region_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
    _flags: u32,
) {
    copy_texture_region(this, dst, x, y, z, src, source_box);
}
extern "system" fn shading_rate(this: This, base: u32, combiners: *const [u32; 2]) {
    if crate::vrs::mode() == crate::vrs::VrsMode::Off {
        return;
    }
    // SAFETY: copy both u32 combiners BY VALUE at record time.
    let comb = (!combiners.is_null()).then(|| unsafe { *combiners });
    front(this).put(SHADING_RATE, &[crate::vrs::pack_shading_rate(base, comb)]);
}

/// Calls that only bind or set state: the card runs nothing for them, so a
/// full wait after them waits for no more than one before them
/// ([`super::wait_share`]).
fn binds_only(op: u64) -> bool {
    [
        Plain::TOPOLOGY as u64,
        Plain::STENCIL_REF as u64,
        Plain::DEPTH_BOUNDS as u64,
        Plain::COMPUTE_TABLE as u64,
        Plain::GRAPHICS_TABLE as u64,
        Plain::COMPUTE_CONSTANT as u64,
        Plain::GRAPHICS_CONSTANT as u64,
        Plain::COMPUTE_VIEW as u64,
        Plain::GRAPHICS_VIEW as u64,
        Plain::SET_PIPELINE as u64,
        Plain::CLEAR_STATE as u64,
        Plain::SAMPLE_MASK as u64,
        VIEWPORTS,
        SCISSORS,
        BLEND_FACTOR,
        HEAPS,
        COMPUTE_CONSTANTS,
        GRAPHICS_CONSTANTS,
        INDEX_BUFFER,
        VERTEX_BUFFERS,
    ]
    .contains(&op)
}

/// The calls that may record a full wait, and nothing else on the card.
fn waits(op: u64) -> bool {
    op == BARRIER || op == BARRIER_GROUPS || op == Plain::SYNC as u64
}

/// Ends [`super::QUIET`] when a stream is done, also if it unwinds.
struct Quiet;

impl Drop for Quiet {
    fn drop(&mut self) {
        super::QUIET.set(None);
    }
}

/// Makes the calls of a stream on `list`: how many, and whether the last one
/// closed it. Once `left` says so only what must not be lost is done.
fn translate(list: This, stream: &[u64], left: impl Fn() -> bool) -> (u64, bool) {
    let (mut i, mut calls, mut closed) = (0, 0, false);
    let mut skip = left();
    let share = super::wait_share();
    let _quiet = share.then(|| {
        super::QUIET.set(Some(0));
        Quiet
    });
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        let w = &stream[i + 1..i + 1 + len];
        i += 1 + len;
        calls += 1;
        if calls % 64 == 0 {
            skip = left();
        }
        if op == UPLOAD {
            // SAFETY: made by `allocate_upload`, named once.
            let block = *unsafe { Box::from_raw(w[0] as *mut Upload) };
            // SAFETY: a list of ours.
            let uploads = unsafe { &(*list.cast::<List>()).uploads };
            held(uploads).push(block);
            continue;
        }
        if op == EXTERNAL {
            // SAFETY: made by `put_external`, named once.
            let work = *unsafe { Box::from_raw(w[0] as *mut super::External) };
            if share {
                super::QUIET.set(Some(0));
            }
            // (A recording let go of drops it unrun.)
            if !skip {
                super::run_external(list, work);
            }
            continue;
        }
        if op == OLDER {
            if !skip {
                older::at_translation(w[0]);
            }
            continue;
        }
        if skip && op != CLOSE && op != RESET {
            continue;
        }
        if share && !binds_only(op) && !waits(op) {
            super::QUIET.set(Some(0));
        }
        if run_plain(op, list, w) {
            continue;
        }
        let n = w.first().map_or(0, |&n| n as usize);
        match op {
            RESET => {
                // (Only whether there is an allocator is looked at.)
                let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
                super::reset(list, allocator, w[0] as This);
            }
            CLOSE => {
                super::close(list);
                closed = true;
            }
            BARRIER => {
                super::barrier(list, n as u32, at_or(w, 1));
            }
            BARRIER_GROUPS => {
                if w[0] & (1u64 << 63) != 0 {
                    super::replay_narrow_barrier_groups(list, (w[0] & 0xFFFF_FFFF) as usize, at_or(w, 1));
                } else {
                    super::barrier_groups(list, n as u32, std::ptr::null());
                }
            }
            VIEWPORTS => state::viewports(list, n as u32, at(w, 1, n)),
            SCISSORS => state::scissors(list, n as u32, at(w, 1, n)),
            BLEND_FACTOR => state::blend_factor(list, at(w, 1, n)),
            HEAPS => state::heaps(list, n as u32, at(w, 1, n)),
            COMPUTE_CONSTANTS => {
                state::compute_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            GRAPHICS_CONSTANTS => {
                state::graphics_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            INDEX_BUFFER => state::index_buffer(list, at(w, 1, n)),
            VERTEX_BUFFERS => {
                let views = if w[1] != 0 { at_or(w, 2) } else { std::ptr::null() };
                state::vertex_buffers(list, w[0] as u32, (w[0] >> 32) as u32, views);
            }
            TARGETS => {
                let mut handles = [0u64; 8];
                let place = |k: usize| w[3 + k * RECORD..].as_ptr() as u64;
                for (k, h) in handles.iter_mut().enumerate().take(n) {
                    if w[1] >> k & 1 != 0 {
                        *h = place(k);
                    }
                }
                let depth = if w[2] != 0 { place(n) } else { 0 };
                state::targets(list, n as u32, handles.as_ptr(), 0, &depth);
            }
            CLEAR_RTV => {
                super::clear_rtv(
                    list,
                    w[1..].as_ptr() as u64,
                    at_or(w, 1 + RECORD),
                    n as u32,
                    at(w, 1 + RECORD + 2, n),
                );
            }
            CLEAR_DSV => {
                super::clear_dsv(
                    list,
                    w[3..].as_ptr() as u64,
                    w[1] as u32,
                    Word::unword(w[2]),
                    (w[1] >> 32) as u8,
                    n as u32,
                    at(w, 3 + RECORD, n),
                );
            }
            COPY_TEXTURE => {
                let step = size_of::<CopyLocation>().div_ceil(8);
                let boxed = (w[1] >> 32) as usize;
                super::copy_texture_region(
                    list,
                    at_or(w, 2),
                    w[0] as u32,
                    (w[0] >> 32) as u32,
                    w[1] as u32,
                    at_or(w, 2 + step),
                    at(w, 2 + 2 * step, boxed),
                );
            }
            OLDER => {}
            SHADING_RATE => {
                let (base, comb) = crate::vrs::unpack_shading_rate(w.first().copied().unwrap_or(0));
                match comb {
                    Some(c) => state::shading_rate(list, base, &c),
                    None => state::shading_rate(list, base, std::ptr::null()),
                }
            }
            _ => {}
        }
    }
    (calls, closed)
}

/// The table of a list whose calls are written down: that of the others with
/// the methods that record replaced (slots as in [`super::METHODS`]).
pub(super) const fn table(newer: bool) -> [*const (); 160] {
    let mut f = super::list_table(newer);
    let mut i = 0;
    while i < MINE.len() {
        let (slot, method) = MINE[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        f[142] = sample_mask as *const ();
        f[146] = barrier_groups as *const ();
        f[148] = allocate_upload as *const ();
    }
    f
}

const MINE: [(usize, *const ()); 56] = [
    (9, list_close as *const ()),
    (10, list_reset as *const ()),
    (11, clear_state as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch_noted as *const ()),
    (15, copy_buffer_region as *const ()),
    (16, copy_texture_region as *const ()),
    (17, copy_resource as *const ()),
    (19, resolve as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, set_pipeline as *const ()),
    (26, barrier as *const ()),
    (28, begin_query as *const ()),
    (29, end_query as *const ()),
    (30, resolve_queries as *const ()),
    (32, heaps as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table as *const ()),
    (37, compute_constant as *const ()),
    (38, graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, graphics_view as *const ()),
    (43, compute_view as *const ()),
    (44, graphics_view as *const ()),
    (45, compute_view as *const ()),
    (46, graphics_view as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    // These go through `external`, which writes them down in their order.
    (53, super::clear_uav_uint as *const ()),
    (54, super::clear_uav_float as *const ()),
    (59, execute_indirect_noted as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (78, dispatch_x_noted as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (124, shading_rate as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, list_reset_x as *const ()),
];

/// `OCHIN_THIN_REPEAT=1`: counts what of each translated list came one to
/// three frames before word for word (an upload's block left out): whole
/// lists, lists of the same calls with other words, single calls, and draws
/// with the calls since the draw before. What translating a list once and
/// running it again could save. Off by default; it only counts.
#[cfg(feature = "diagnostics")]
mod repeat {
    use super::*;
    use std::collections::HashMap;
    use std::sync::LazyLock;

    pub(super) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("OCHIN_THIN_REPEAT").is_some_and(|v| v == "1"))
    }

    /// Lists, again, their us; same calls again; calls, again; indirect, again;
    /// draws, again; draws with their state again, the calls of those.
    static COUNTS: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];

    /// Hash to the frame it was last seen in.
    #[derive(Default)]
    struct Seen {
        frame: u64,
        lists: HashMap<u64, u64>,
        shapes: HashMap<u64, u64>,
        calls: HashMap<u64, u64>,
        groups: HashMap<u64, u64>,
    }
    static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

    fn mix(h: u64, w: u64) -> u64 {
        (h.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95)
    }

    /// Seen in one of the three frames before `now`.
    fn again(m: &mut HashMap<u64, u64>, h: u64, now: u64) -> bool {
        m.insert(h, now).is_some_and(|f| f < now && f + 3 >= now)
    }

    fn is_draw(op: u64) -> bool {
        [Plain::DRAW, Plain::DRAW_INDEXED, Plain::DISPATCH, Plain::DISPATCH_X, Plain::DISPATCH_MESH]
            .into_iter()
            .chain([Plain::DISPATCH_MESH_X, Plain::EXECUTE_INDIRECT])
            .any(|p| p as u64 == op)
    }

    /// A list closed after `us` microseconds of translation; `kept` its words.
    pub(super) fn closed(kept: &[Vec<u64>], us: u64) {
        let (mut list, mut shape, mut group, mut in_group) = (0u64, 0u64, 0u64, 0u64);
        let mut calls: Vec<(u64, u64)> = Vec::new();
        let mut groups: Vec<(u64, u64)> = Vec::new();
        for stream in kept {
            let mut i = 0;
            while i < stream.len() {
                let head = stream[i];
                let (op, len) = (head & 0xffff, (head >> 16) as usize);
                let w = &stream[i + 1..i + 1 + len];
                i += 1 + len;
                if op == UPLOAD {
                    continue;
                }
                let call = w.iter().fold(mix(0, head), |h, &x| mix(h, x));
                list = mix(list, call);
                shape = mix(shape, op);
                group = mix(group, call);
                in_group += 1;
                calls.push((call, op));
                if is_draw(op) {
                    groups.push((group, in_group));
                    (group, in_group) = (0, 0);
                }
            }
        }
        let now = crate::queue::presented();
        let mut seen = held(&SEEN);
        let s = &mut *seen;
        if s.frame != now {
            s.frame = now;
            for m in [&mut s.lists, &mut s.shapes, &mut s.calls, &mut s.groups] {
                m.retain(|_, f| *f + 3 >= now);
            }
        }
        let mut c = [0u64; 12];
        c[0] = 1;
        if again(&mut s.lists, list, now) {
            c[1] = 1;
            c[2] = us;
        }
        c[3] = again(&mut s.shapes, shape, now) as u64;
        for &(h, op) in &calls {
            let a = again(&mut s.calls, h, now) as u64;
            c[4] += 1;
            c[5] += a;
            if op == Plain::EXECUTE_INDIRECT as u64 {
                c[6] += 1;
                c[7] += a;
            }
            if is_draw(op) {
                c[8] += 1;
                c[9] += a;
            }
        }
        for &(h, n) in &groups {
            if again(&mut s.groups, h, now) {
                c[10] += 1;
                c[11] += n;
            }
        }
        drop(seen);
        for (k, v) in c.into_iter().enumerate() {
            COUNTS[k].fetch_add(v, Relaxed);
        }
    }

    pub(super) fn line(frames: f64) {
        let c: Vec<f64> = COUNTS.iter().map(|c| c.swap(0, Relaxed) as f64 / frames).collect();
        tracing::info!(
            "translated lists word for word as one to three frames before, per frame (OCHIN_THIN_REPEAT): lists {:.1} of {:.1} ({:.1} ms of translation), same calls {:.1}; calls {:.0} of {:.0}, indirect {:.0} of {:.0}, draws {:.0} of {:.0}; draws with the calls in front {:.0} ({:.0} calls)",
            c[1],
            c[0],
            c[2] / 1000.0,
            c[3],
            c[5],
            c[4],
            c[7],
            c[6],
            c[9],
            c[8],
            c[10],
            c[11]
        );
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::{CLOSE, Plain, repeats};

    /// A stream holding one call, and where it begins (behind another word).
    fn written(op: u64, args: &[u64]) -> (Vec<u64>, Option<usize>) {
        let mut words = vec![7, op | (args.len() as u64) << 16];
        words.extend_from_slice(args);
        (words, Some(1))
    }

    fn after(first: (u64, &[u64]), op: u64, args: &[u64]) -> bool {
        let (words, last) = written(first.0, first.1);
        repeats(&words, last, op, args)
    }

    #[test]
    fn a_state_call_written_again_is_a_repeat() {
        let pipeline = Plain::SET_PIPELINE as u64;
        let table = Plain::GRAPHICS_TABLE as u64;
        assert!(after((pipeline, &[0x1000]), pipeline, &[0x1000]));
        assert!(after((table, &[2, 0x5000]), table, &[2, 0x5000]));
    }

    #[test]
    fn another_call_or_other_words_are_not() {
        let table = Plain::GRAPHICS_TABLE as u64;
        assert!(!after((table, &[2, 0x5000]), table, &[2, 0x5008]));
        assert!(!after(
            (table, &[2, 0x5000]),
            Plain::COMPUTE_TABLE as u64,
            &[2, 0x5000]
        ));
        // The words that end a call are not taken for a call: a draw whose
        // base vertex is 4 and first instance 0 (TOPOLOGY's number), then
        // topology 4.
        let draw = Plain::DRAW_INDEXED as u64;
        assert!(!after(
            (draw, &[36, 1, 0, 4, 0]),
            Plain::TOPOLOGY as u64,
            &[4]
        ));
        // A constant at the offset that is CLOSE's number, then the close.
        assert!(!after(
            (Plain::COMPUTE_CONSTANT as u64, &[0, 7, CLOSE]),
            CLOSE,
            &[]
        ));
    }

    #[test]
    fn work_is_done_each_time() {
        for op in [
            Plain::DRAW,
            Plain::DISPATCH,
            Plain::COPY_RESOURCE,
            Plain::WRITE32,
            Plain::SYNC,
        ] {
            let op = op as u64;
            assert!(!after((op, &[1, 1, 1]), op, &[1, 1, 1]));
        }
        assert!(!after((CLOSE, &[]), CLOSE, &[]));
    }

    #[test]
    fn nothing_may_be_written_between() {
        let table = Plain::GRAPHICS_TABLE as u64;
        let (mut words, last) = written(table, &[2, 0x5000]);
        words.push(0);
        assert!(!repeats(&words, last, table, &[2, 0x5000]));
        assert!(!repeats(&words, None, table, &[2, 0x5000]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The pipeline the tests take for one of the bake's.
    pub(super) const BAKE: This = 0x1000 as This;

    /// What the tests' translation saw: the value of each `TOPOLOGY` call,
    /// and whether the title's thread translated it.
    static LOG: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    thread_local! { static TITLE: Cell<bool> = const { Cell::new(false) }; }

    /// [`super::translate`] in the tests: no list is made, the calls are
    /// written into [`LOG`].
    pub(super) fn translate(_list: This, stream: &[u64]) -> (u64, bool) {
        let (mut i, mut calls, mut closed) = (0, 0, false);
        while i < stream.len() {
            let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
            let w = &stream[i + 1..i + 1 + len];
            i += 1 + len;
            calls += 1;
            if op == CLOSE {
                closed = true;
            } else if op == Plain::TOPOLOGY as u64 {
                held(&LOG).push((w[0], TITLE.get()));
            }
        }
        (calls, closed)
    }

    /// A list that binds a pipeline of the bake is translated at the
    /// title's calls from there on, after what it and other lists handed
    /// over before, and written down again once it binds another; the
    /// other lists are not.
    #[test]
    fn a_bake_is_translated_at_the_call_after_what_came_before() {
        TITLE.set(true);
        let stop = Arc::new(AtomicBool::new(false));
        // A slow thread of ours.
        let worker = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                loop {
                    let next = {
                        let ready = held(&READY);
                        let (mut ready, _) = WORK
                            .wait_timeout_while(ready, std::time::Duration::from_millis(10), |r| r.is_empty())
                            .unwrap_or_else(|e| e.into_inner());
                        ready.pop_front()
                    };
                    match next {
                        Some(r) => {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                            r.run();
                        }
                        None if stop.load(Acquire) => break,
                        None => {}
                    }
                }
            })
        };
        let topology = Plain::TOPOLOGY as u64;
        let (mut a, mut b) = (Front::default(), Front::default());
        a.begin(0, std::ptr::null());
        b.begin(0, std::ptr::null());
        b.put(topology, &[1]);
        b.hand_over();
        a.put(topology, &[2]);
        assert!(held(&LOG).is_empty());
        a.bound(bakes(BAKE));
        {
            let mut log = held(&LOG).clone();
            log.sort();
            assert_eq!(log, [(1, false), (2, false)]);
        }
        a.put(topology, &[3]);
        assert_eq!(held(&LOG).last(), Some(&(3, true)));
        b.put(topology, &[4]);
        a.bound(bakes(std::ptr::null()));
        a.put(topology, &[5]);
        assert_eq!(held(&LOG).len(), 3);
        a.close();
        b.close();
        a.recording.as_ref().unwrap().wait();
        b.recording.as_ref().unwrap().wait();
        let log = held(&LOG).clone();
        assert_eq!(log.len(), 5);
        assert!(log[3..].contains(&(4, false)) && log[3..].contains(&(5, false)));
        stop.store(true, Release);
        worker.join().unwrap();
    }

    /// Every method of the tables that records is written down too: what is
    /// left in both tables alike records nothing.
    #[test]
    fn every_recording_method_is_written_down() {
        const NOTHING: [usize; 13] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 33, 34, 73, 99];
        let mine: Vec<usize> = MINE.iter().map(|m| m.0).collect();
        for (slot, _) in METHODS.iter().chain(MORE_METHODS.iter()) {
            assert!(mine.contains(slot) != NOTHING.contains(slot), "slot {slot}");
        }
        for &slot in &mine {
            assert!(
                METHODS.iter().chain(MORE_METHODS.iter()).any(|m| m.0 == slot),
                "slot {slot} is written down and not there"
            );
        }
    }

    /// Arguments come out of a stream as they went in.
    #[test]
    fn a_stream_gives_back_what_was_written() {
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.put(Plain::DRAW_INDEXED as u64, &[3, 1, 0, Word::word(-7i32), 5]);
        let viewport = [1.0f32, 2.0, 3.0, 4.0, 0.0, 1.0];
        f.put_with(VIEWPORTS, &[1], &[bytes_of(viewport.as_ptr(), 6)]);
        f.put_with(COMPUTE_CONSTANTS, &[4 | 2 << 32, 3], &[bytes_of([7u32, 8, 9].as_ptr(), 3)]);
        let s = std::mem::take(&mut f.words);
        assert_eq!((s[0] & 0xffff, s[0] >> 16), (Plain::DRAW_INDEXED as u64, 5));
        assert_eq!(<i32 as Word>::unword(s[4]), -7);
        let w = &s[6..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16, w[1]), (VIEWPORTS, 4, 1));
        // SAFETY: what was written just now.
        assert_eq!(unsafe { *at::<[f32; 6]>(&w[1..], 1, 1) }, viewport);
        let w = &w[5..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16), (COMPUTE_CONSTANTS, 4));
        // SAFETY: as above.
        assert_eq!(unsafe { *at::<[u32; 3]>(&w[1..], 2, 3) }, [7, 8, 9]);
        assert!(at::<u32>(&w[1..], 2, 0).is_null());
    }

    /// Work of ours written down in a stream is taken out of it once: run
    /// on the list the stream is translated on, or dropped unrun when the
    /// recording was let go of (or there is no host list).
    #[test]
    fn external_work_is_taken_out_once() {
        use std::sync::atomic::AtomicUsize;
        struct Counted(Arc<AtomicUsize>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.fetch_add(1, Relaxed);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let ran = Arc::new(AtomicUsize::new(0));
        let make = || -> super::super::External {
            let guard = Counted(dropped.clone());
            let ran = ran.clone();
            Box::new(move |_| {
                let _kept = &guard;
                ran.fetch_add(1, Relaxed);
                true
            })
        };
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        f.put(Plain::TOPOLOGY as u64, &[4]);
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        let s = std::mem::take(&mut f.words);
        let (calls, closed) = super::translate(std::ptr::null(), &s, || true);
        assert_eq!((calls, closed), (3, false));
        assert_eq!((ran.load(Relaxed), dropped.load(Relaxed)), (0, 2));
        // Not let go of, but without a host list behind it: dropped unrun.
        f.put(EXTERNAL, &[Box::into_raw(Box::new(make())) as u64]);
        let s = std::mem::take(&mut f.words);
        assert_eq!(super::translate(std::ptr::null(), &s, || false), (1, false));
        assert_eq!((ran.load(Relaxed), dropped.load(Relaxed)), (0, 3));
        f.recording = None;
    }

    /// Of the calls a stream holds, only those that leave the card idle
    /// count as bindings, and waits are told apart from them.
    #[test]
    fn bindings_record_no_work() {
        let work = [
            Plain::DRAW as u64,
            Plain::DRAW_INDEXED as u64,
            Plain::DISPATCH as u64,
            Plain::DISPATCH_X as u64,
            Plain::DISPATCH_MESH as u64,
            Plain::DISPATCH_MESH_X as u64,
            Plain::COPY_BUFFER as u64,
            Plain::COPY_RESOURCE as u64,
            Plain::COPY_RESOURCE_X as u64,
            Plain::COPY_MEMORY as u64,
            Plain::RESOLVE as u64,
            Plain::RESOLVE_QUERIES as u64,
            // (A query's begin and end bracket draws: counted as work, as the
            // waits take them, until someone shows the card runs nothing for them.)
            Plain::BEGIN_QUERY as u64,
            Plain::END_QUERY as u64,
            Plain::EXECUTE_INDIRECT as u64,
            Plain::WRITE32 as u64,
            Plain::WRITE64 as u64,
            Plain::WAIT_VALUE as u64,
            Plain::WAIT_VALUE64 as u64,
            RESET,
            CLOSE,
            UPLOAD,
            TARGETS,
            CLEAR_RTV,
            CLEAR_DSV,
            COPY_TEXTURE,
        ];
        for op in work {
            assert!(!binds_only(op) && !waits(op), "op {op}");
        }
        for op in [BARRIER, BARRIER_GROUPS, Plain::SYNC as u64] {
            assert!(waits(op) && !binds_only(op), "op {op}");
        }
        let named = (0..=COPY_TEXTURE).filter(|&op| binds_only(op) || waits(op) || work.contains(&op)).count();
        assert_eq!(named as u64, COPY_TEXTURE + 1, "a call is in no list");
    }

    /// A view's record is the one at the call, also if its slot is written
    /// again right after.
    #[test]
    #[allow(unused_assignments)] // slot[1] is written only to show the record keeps what was there at the call
    fn a_target_is_the_one_at_the_call() {
        let mut slot = [0x5256_5476u64, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let kept = record(slot.as_ptr() as u64);
        std::hint::black_box(&mut slot)[1] = 99;
        assert_eq!(kept[1], 2);
        assert_eq!(record(0), [0; RECORD]);
    }

    #[test]
    fn return_back_is_idempotent_and_reclaim_back_handles_refs_zero() {
        let r = Recording::new(0);
        let dummy = Box::into_raw(super::super::boxed(0, std::ptr::null(), true)) as usize;
        {
            let mut inner = held(&r.inner);
            inner.back = dummy;
            inner.closed = false;
        }
        // Open recording must not return its backing list yet.
        r.return_back();
        assert_eq!(held(&r.inner).back, dummy);

        // Once closed, `return_back` detaches the backing pointer once and is idempotent.
        held(&r.inner).closed = true;
        r.return_back();
        assert_eq!(held(&r.inner).back, 0);
        r.return_back();
        // Pull our synthetic `dummy` back out of `BACKS` and exercise direct
        // `reclaim_back` on a `refs == 0` backing `Box<List>`.
        let popped = {
            let mut backs = held(&BACKS);
            let pos = backs.iter().position(|&p| p == dummy).expect("dummy pushed to BACKS");
            backs.remove(pos)
        };
        // SAFETY: `popped` is our uniquely owned synthetic `Box::into_raw` list.
        unsafe { reclaim_back(popped) };
    }

    #[test]
    fn a_list_waits_for_those_closed_before_it_began() {
        let mut order = Order::<char>::new();
        let c = order.stamp();
        let c_closed = order.closed();
        let d = order.stamp();
        let e = order.stamp();
        let d_closed = order.closed();
        let e_closed = order.closed();
        assert!(order.may_run(c));
        assert!(!order.may_run(d) && !order.may_run(e));
        order.hold(e, 'e');
        order.hold(d, 'd');
        assert_eq!(order.finished(c_closed), ['d', 'e']);
        assert!(order.may_run(d) && order.may_run(e));
        let f = order.stamp();
        assert!(!order.may_run(f));
        order.hold(f, 'f');
        assert!(order.finished(e_closed).is_empty());
        assert_eq!(order.finished(d_closed), ['f']);
        assert!(order.pending.is_empty() && order.held.is_empty());
        let (g, g_closed) = (order.stamp(), order.closed());
        let (h, _) = (order.stamp(), order.closed());
        assert!(g < g_closed && order.may_run(g) && !order.may_run(h));
    }

    #[test]
    fn split_checkpoint_keeps_last_full_binding_and_partial_order() {
        let mut plan = SplitPlan::default();
        let cmd = |op, args: &[u64]| {
            let mut out = vec![op | ((args.len() as u64) << 16)];
            out.extend_from_slice(args);
            out
        };
        let reset = cmd(RESET, &[1]);
        let old = cmd(Plain::SET_PIPELINE as u64, &[2]);
        let a = cmd(Plain::GRAPHICS_CONSTANT as u64, &[0, 7, 0]);
        let b = cmd(Plain::GRAPHICS_CONSTANT as u64, &[0, 8, 1]);
        let new = cmd(Plain::SET_PIPELINE as u64, &[3]);
        let draw = cmd(Plain::DRAW as u64, &[3, 1, 0, 0]);
        assert!(plan.follow(&[reset.clone(), old, a.clone(), draw, b.clone(), new.clone()].concat()));
        assert_eq!(plan.checkpoint().unwrap(), [reset, a, b, new].concat());
        assert!(!plan.follow(&cmd(Plain::WAIT_VALUE as u64, &[0, 0, 0])));
        assert!(!plan.follow(&cmd(UPLOAD, &[1])));
    }

    #[test]
    fn split_checkpoint_refuses_unbounded_partial_state_and_unknown_words() {
        let mut plan = SplitPlan::default();
        assert!(plan.follow(&[RESET | (1 << 16), 0]));
        let command = [Plain::GRAPHICS_CONSTANT as u64 | (3 << 16), 0, 1, 0];
        let mut accepted = true;
        for _ in 0..SPLIT_MAX_CHECKPOINT_WORDS {
            if !plan.follow(&command) {
                accepted = false;
                break;
            }
        }
        assert!(!accepted);
        let mut plan = SplitPlan::default();
        assert!(!plan.follow(&[0xffff]));
        assert!(!plan.follow(&[RESET | (1 << 16)]));
    }
}
