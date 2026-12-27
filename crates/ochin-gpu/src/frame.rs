//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Event clocks start together and share an interval, while a missed
//! blocking wait can shift one clock. The token is the frame number. Each event
//! kind (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin with
//! "token on time-out" (starting its next frame at once) and is paced by a
//! blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
//!
//! `OCHIN_FRAME_INTERVAL_MS=<ms>` ticks at that interval whatever the
//! title sets (16.667: 60 a second; 0: no wait at all, every wait ends at
//! once); unset, the title's interval as before. The loader gives the title
//! the matching frame rate too (`ochin_loader::frame_rate`), as the title
//! would otherwise keep to its 30 with a limiter of its own.
//!
//! `OCHIN_FRAME_INTERVAL_DRAWS=<n>` (with one of the two above; unset, as
//! before): that interval only for frames of the world, the title's own
//! 33.3 ms for the opening animation, videos and menus ([`frame_drew`]).
//!
//! `OCHIN_FRAME_PACING` (on by default; `0`/`off`/`false`/`no` disables):
//! adaptive blocking-flip pacer (`frame/framepace.rs`) that evens out frame
//! delivery when the title cannot hold its cap, resets across >250 ms loading
//! gaps, and suspends holds while DLSS/FSR/Streamline Frame Generation is
//! active.
//!
//! `OCHIN_FRAME_WAITABLE_TIMER` (on by default; `0`/`off`/`false`/`no` disables):
//! per-thread reusable Windows high-resolution waitable deadline timer with a
//! 600 us final spin tail.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

mod framepace;

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Only this event is the blocking flip before Present. Later kinds
/// share its clock slot but must never feed the adaptive controller.
const FLIP: u32 = 2;
const EVENT_KINDS: usize = 3;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);
/// Final spin-wait margin before a frame-wait deadline (`1.5 ms`), absorbing
/// Windows `sleep()` timer overshoot (~0.5-1.5 ms) for smooth 30/40/60/120 FPS
/// cap frame pacing.
const SPIN_MARGIN: Duration = Duration::from_micros(1500);
/// Final spin when reusing a Windows high-resolution waitable timer.
const TIMER_MARGIN: Duration = Duration::from_micros(600);

fn opt_in(value: Option<&str>) -> bool {
    value.is_some_and(|s| {
        let s = s.trim();
        s == "1"
            || s.eq_ignore_ascii_case("on")
            || s.eq_ignore_ascii_case("true")
            || s.eq_ignore_ascii_case("yes")
    })
}

/// Relative due time in negative 100 ns units and a finite timeout in ms.
/// Never pass a zero (absolute) due time or INFINITE to the OS.
#[cfg(any(windows, test))]
fn timer_request(coarse: Duration) -> Option<(i64, u32)> {
    let ticks = i64::try_from(coarse.as_nanos().div_ceil(100)).ok()?;
    // A hang backstop only. Coalesced kernel ticks can outlast a short guard.
    let timeout = u32::try_from(coarse.as_millis()).ok()?.checked_add(50)?;
    (ticks != 0 && timeout != u32::MAX).then_some((-ticks, timeout))
}

#[cfg(windows)]
mod waitable {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SYNCHRONIZATION_SYNCHRONIZE,
        SetWaitableTimer, TIMER_MODIFY_STATE, WaitForSingleObject,
    };

    // Each calling thread reuses its own unnamed high-resolution timer and a
    // shorter spin tail. A shared timer could reset another thread's pending
    // frame event.
    thread_local! {
        static TIMER: Option<OwnedHandle> = open();
    }

    pub(super) fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| {
            let enabled = framepace::parse(std::env::var("OCHIN_FRAME_WAITABLE_TIMER").ok().as_deref());
            if enabled {
                tracing::info!(
                    spin_us = TIMER_MARGIN.as_micros() as u64,
                    "frame pacing: using per-thread waitable deadline timers (OCHIN_FRAME_WAITABLE_TIMER)"
                );
            }
            enabled
        })
    }

    fn open() -> Option<OwnedHandle> {
        // SAFETY: unnamed, auto-reset timer with default security attributes.
        let raw = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        if raw.is_null() {
            return None;
        }
        // SAFETY: this fresh handle has a single owner and closes at TLS teardown.
        Some(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    pub(super) fn sleep_until(wake: Instant) -> bool {
        let result = TIMER
            .try_with(|timer| {
                let Some(timer) = timer else {
                    return WAIT_FAILED;
                };
                // Creation or preemption can use up the entire coarse wait.
                let coarse = wake.saturating_duration_since(Instant::now());
                if coarse.is_zero() {
                    return WAIT_OBJECT_0;
                }
                let Some((due, timeout)) = timer_request(coarse) else {
                    return WAIT_FAILED;
                };
                let handle = timer.as_raw_handle();
                // SAFETY: the timer stays live and private to this thread. The
                // kernel copies due synchronously. No callback or repeat period.
                unsafe {
                    if SetWaitableTimer(handle, &due, 0, None, std::ptr::null(), 0) == 0 {
                        return WAIT_FAILED;
                    }
                    WaitForSingleObject(handle, timeout)
                }
            })
            .unwrap_or(WAIT_FAILED);
        if result == WAIT_TIMEOUT {
            static TIMEOUT_WARN: std::sync::Once = std::sync::Once::new();
            TIMEOUT_WARN.call_once(|| {
                tracing::warn!("frame pacing: waitable timer guard timed out, using the usual wait")
            });
        } else if result != WAIT_OBJECT_0 {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| {
                tracing::warn!(
                    "frame pacing: waitable timer unavailable or failed, using the usual wait"
                )
            });
        }
        result == WAIT_OBJECT_0
    }

    #[test]
    fn timers_are_reused_but_never_shared_between_callers() {
        fn id() -> Option<usize> {
            TIMER.with(|t| t.as_ref().map(|h| h.as_raw_handle() as usize))
        }
        let first = id();
        assert_eq!(first, id());
        let other = std::thread::spawn(id).join().unwrap();
        if let (Some(first), Some(other)) = (first, other) {
            assert_ne!(first, other);
        }
    }
}

/// Splits a wait duration into `(coarse_sleep, spin_tail)`: sleeps up to
/// [`SPIN_MARGIN`] before the deadline and spins the remaining tail.
fn sleep_spin_split(wait: Duration) -> (Duration, Duration) {
    if wait.is_zero() {
        return (Duration::ZERO, Duration::ZERO);
    }
    if wait > SPIN_MARGIN {
        (wait - SPIN_MARGIN, SPIN_MARGIN)
    } else {
        (Duration::ZERO, wait)
    }
}

/// Measure actual blocking against the original target, including coarse overshoot.
fn wait_until(
    deadline: Instant,
    now: impl FnMut() -> Instant,
    sleep: impl FnOnce(Duration),
) -> (Duration, Duration) {
    wait_with_timer(deadline, now, sleep, None::<fn(Instant) -> bool>)
}

fn wait_with_timer(
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    sleep: impl FnOnce(Duration),
    timer: Option<impl FnOnce(Instant) -> bool>,
) -> (Duration, Duration) {
    let began = now();
    let fallback = match timer {
        None => Some(began),
        Some(wait) => {
            if deadline.saturating_duration_since(began) <= TIMER_MARGIN
                || wait(deadline - TIMER_MARGIN)
            {
                None
            } else {
                // Never restart a relative sleep after a failed arm or wait.
                Some(now())
            }
        }
    };
    if let Some(start) = fallback {
        let (coarse, _) = sleep_spin_split(deadline.saturating_duration_since(start));
        if !coarse.is_zero() {
            sleep(coarse);
        }
    }
    let mut end = began;
    if end < deadline {
        end = now();
        while end < deadline {
            std::hint::spin_loop();
            end = now();
        }
    }
    (
        end.saturating_duration_since(began),
        end.saturating_duration_since(deadline),
    )
}

fn wait_for_deadline(deadline: Instant) -> (Duration, Duration) {
    #[cfg(windows)]
    if waitable::enabled() {
        return wait_with_timer(
            deadline,
            Instant::now,
            std::thread::sleep,
            Some(waitable::sleep_until),
        );
    }
    wait_until(deadline, Instant::now, std::thread::sleep)
}

static TITLE_RATE_PATCH_FAILED: AtomicBool = AtomicBool::new(false);

/// Leave the coupled millisecond override off when the loader could not
/// patch all of the title's rate and simulation settings.
pub fn decline_coupled_interval() {
    TITLE_RATE_PATCH_FAILED.store(true, Ordering::Relaxed);
}

/// `OCHIN_FRAME_INTERVAL_MS`: the interval asked for in place of the
/// title's (zero: no wait). Read once.
fn asked() -> Option<Duration> {
    if TITLE_RATE_PATCH_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    static ASKED: OnceLock<Option<Duration>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let spec = std::env::var("OCHIN_FRAME_INTERVAL_MS").ok()?;
        let ms = parse_ms(&spec);
        match ms {
            Some(d) => tracing::info!(
                interval = ?d,
                "frame interval of ours in place of the title's (OCHIN_FRAME_INTERVAL_MS)"
            ),
            None => tracing::warn!(
                spec,
                "OCHIN_FRAME_INTERVAL_MS: expected milliseconds from 0 to 1000; the title's interval kept"
            ),
        }
        ms
    })
}

/// `16.667` -> 16,667 us; 0 -> zero; negative, more than a second or not a
/// number -> `None`.
fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

#[derive(Clone, Copy)]
struct Clock {
    start: Instant,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

/// Shared cap interval with independent per-event phase clocks and an adaptive
/// blocking-flip controller scoped to this cap generation.
struct Timer {
    generation: u64,
    interval: Duration,
    /// Unpaced base interval (title / `OCHIN_FRAME_INTERVAL_*` / `frame_drew`),
    /// restored whenever adaptive frame-gen pacing (`OCHIN_FG_PACE`) turns off.
    base_interval: Duration,
    clocks: [Clock; EVENT_KINDS],
    // A restart drops the old history. A flip still waiting on that cap
    // can finish without publishing its release into the new controller.
    pacer: Option<Arc<Mutex<framepace::Pacer>>>,
}

impl Timer {
    fn new(start: Instant, interval: Duration, base_interval: Duration, first: u64) -> Self {
        Self {
            generation: 0,
            interval,
            base_interval,
            clocks: [Clock { start, first }; EVENT_KINDS],
            pacer: None,
        }
    }

    fn flip_pacer(
        &mut self,
        kind: u32,
        plan: &Plan,
        pacing: Pacing,
        generating: bool,
    ) -> Option<Arc<Mutex<framepace::Pacer>>> {
        // Generation owns presentation pacing. Discard the old controller
        // even on a poll, without disturbing any in-flight wait or native tick.
        if kind == FLIP && generating {
            self.pacer = None;
            return None;
        }
        if kind != FLIP || plan.poll || plan.hr != S_OK || self.interval.is_zero() {
            return None;
        }
        if !pacing.adaptive {
            self.pacer = None;
            return None;
        }
        Some(Arc::clone(self.pacer.get_or_insert_with(Default::default)))
    }
}

#[derive(Default)]
struct FrameClock {
    timer: Option<Timer>,
    /// The last completed tick per event, serialized with cap changes by CLOCK.
    last: [u64; EVENT_KINDS],
}

impl FrameClock {
    fn timer_at(&mut self, now: Instant) -> &mut Timer {
        self.timer.get_or_insert_with(|| {
            let base = asked().or_else(interval_override).unwrap_or(SIXTIETH);
            Timer::new(now, base.max(fg_pace_duration()), base, 0)
        })
    }

    fn restart(&mut self, interval: Duration, base_interval: Duration) {
        // A new interval starts from now, after the last tick handed out.
        let first = self.last.iter().copied().max().unwrap_or(0);
        let mut timer = Timer::new(Instant::now(), interval, base_interval, first);
        timer.generation = self
            .timer
            .as_ref()
            .map_or(0, |old| old.generation.wrapping_add(1));
        self.timer = Some(timer);
    }

    fn apply_interval(&mut self, effective: Duration, base_interval: Duration) {
        if let Some(timer) = self.timer.as_mut() {
            timer.base_interval = base_interval;
            if timer.interval == effective {
                return;
            }
        }
        self.restart(effective, base_interval);
    }

    fn complete(&mut self, index: usize, generation: u64, plan: &Plan, arrival: Instant) {
        let Some(timer) = &mut self.timer else { return };
        if timer.generation != generation {
            return;
        }
        timer.clocks[index].finish_hold(plan, arrival);
        self.last[index] = self.last[index].max(plan.tick);
    }
}

static CLOCK: Mutex<FrameClock> = Mutex::new(FrameClock {
    timer: None,
    last: [0; EVENT_KINDS],
});
static FRAME: AtomicU64 = AtomicU64::new(0);
static INTERVAL_US: AtomicU32 = AtomicU32::new(0);
/// Current adaptive frame-generation pace interval in microseconds (0: off).
static FG_PACE_US: AtomicU64 = AtomicU64::new(0);
/// Whether DLSS-G / FSR 3 / Streamline Frame Generation was active on the last present.
static FG_GENERATING: AtomicBool = AtomicBool::new(false);

/// Record whether frame generation (DLSS-G / FSR 3 FG) is actively generating
/// frames on presentation so adaptive blocking-flip holds pause automatically.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn set_fg_active(active: bool) {
    FG_GENERATING.store(active, Ordering::Relaxed);
}

fn fg_generating() -> bool {
    FG_GENERATING.load(Ordering::Relaxed)
}

fn fg_pace_duration() -> Duration {
    Duration::from_micros(FG_PACE_US.load(Ordering::Relaxed))
}

fn clock() -> std::sync::MutexGuard<'static, FrameClock> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `OCHIN_FRAME_INTERVAL_US=<n>`: frames begin every `n` microseconds
/// whatever interval the title sets (16667: 60 a second, 8333: 120, 1000:
/// as fast as frames are made). The title sets 33,333 us (30 a second)
/// against the 60 Hz mode it is offered; it times its own frames with the
/// performance counter, so a shorter interval is a higher frame rate, not a
/// faster game. Values outside 1,000..=1,000,000 are ignored.
fn interval_override() -> Option<Duration> {
    static OVERRIDE: OnceLock<Option<Duration>> = OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        let us = std::env::var("OCHIN_FRAME_INTERVAL_US")
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        let interval = (1_000..=1_000_000)
            .contains(&us)
            .then(|| Duration::from_micros(us));
        match interval {
            Some(interval) => {
                tracing::info!(?interval, "OCHIN_FRAME_INTERVAL_US: frame interval overridden")
            }
            None => tracing::warn!(
                us,
                "OCHIN_FRAME_INTERVAL_US outside 1000..=1000000: ignored"
            ),
        }
        interval
    })
}

/// `OCHIN_FRAME_INTERVAL_DRAWS=<n>`: with `OCHIN_FRAME_INTERVAL_MS` or
/// `_US`, the interval asked for only after a frame that ran `n` draws or
/// more, and the title's own 33.3 ms after the others (from the start, and
/// again after [`FEW_IN_A_ROW`] of them in a row). Unset: the interval asked
/// for on every frame, as before. 500 is the line [`crate::world_frame`]
/// draws between the world and what comes before it.
fn interval_from_draws() -> Option<u64> {
    static LEAST: OnceLock<Option<u64>> = OnceLock::new();
    *LEAST.get_or_init(|| {
        let spec = std::env::var("OCHIN_FRAME_INTERVAL_DRAWS").ok()?;
        let least = spec.trim().parse::<u64>().ok();
        match least {
            Some(least) => tracing::info!(
                least,
                "the asked frame interval only for frames of that many draws or more (OCHIN_FRAME_INTERVAL_DRAWS)"
            ),
            None => tracing::warn!(
                spec,
                "OCHIN_FRAME_INTERVAL_DRAWS: expected a number of draws; ignored"
            ),
        }
        least
    })
}

/// The title's own interval of menus and videos.
const THIRTIETH: Duration = Duration::from_micros(33_333);

/// Frames in a row under the line before the title's own interval comes back.
const FEW_IN_A_ROW: u64 = 30;

/// The interval after `few` frames in a row under the line, `fast` being
/// the one asked for.
fn by_draws(few: u64, fast: Duration) -> Duration {
    if few >= FEW_IN_A_ROW {
        THIRTIETH.max(fast)
    } else {
        fast
    }
}

/// At a present: the frame ran `draws` draws on the host. The clock ticks by
/// what [`interval_from_draws`] says of it from now on.
pub(crate) fn frame_drew(draws: u64) {
    let (Some(least), Some(fast)) = (
        interval_from_draws(),
        asked().or_else(interval_override),
    ) else {
        return;
    };
    // From the start as after many frames under the line: the opening.
    static FEW: AtomicU64 = AtomicU64::new(u64::MAX / 2);
    let few = if draws < least {
        FEW.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        FEW.store(0, Ordering::Relaxed);
        0
    };
    let wanted = by_draws(few, fast);
    let mut guard = clock();
    let Some(timer) = guard.timer.as_mut() else {
        return;
    };
    timer.base_interval = wanted;
    let effective = wanted.max(fg_pace_duration());
    if timer.interval == effective {
        return;
    }
    guard.restart(effective, wanted);
    tracing::info!(
        interval = ?effective,
        draws,
        "frame interval by the frame's draws (OCHIN_FRAME_INTERVAL_DRAWS)"
    );
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    period: u32,
    flags: u32,
) -> HRESULT {
    let asked_by_title = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    // OCHIN_FRAME_INTERVAL_MS first, then OCHIN_FRAME_INTERVAL_US.
    // The loader patches the title's own rate to the same interval, so its
    // limiter does not keep a 33.3 ms tick under a 1 ms clock.
    let interval = asked()
        .or_else(interval_override)
        .unwrap_or(asked_by_title);
    let effective = interval.max(fg_pace_duration());
    tracing::info!(
        interval = ?effective,
        base = ?interval,
        title = ?asked_by_title,
        period,
        flags,
        "frame interval"
    );
    clock().apply_interval(effective, interval);
    S_OK
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub(crate) fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// For tests of what is done once a frame.
#[cfg(test)]
pub(crate) fn test_advance() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

fn parse_flip_rebase(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        v == "0"
            || v.eq_ignore_ascii_case("off")
            || v.eq_ignore_ascii_case("false")
            || v.eq_ignore_ascii_case("no")
    })
}

fn flip_rebase() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| parse_flip_rebase(std::env::var("OCHIN_FLIP_REBASE").ok().as_deref()))
}

fn parse_catch_up(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

fn catch_up() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = parse_catch_up(std::env::var("OCHIN_FRAME_CATCH_UP").ok().as_deref());
        if enabled {
            tracing::info!(
                "frame pacing: OCHIN_FRAME_CATCH_UP=1, short waits can take the latest missed tick"
            );
        }
        enabled
    })
}

fn late_waits() -> bool {
    static SLEEP: OnceLock<bool> = OnceLock::new();
    *SLEEP.get_or_init(|| std::env::var_os("OCHIN_LATE_WAITS").is_some_and(|v| v == "1"))
}

#[derive(Clone, Copy)]
struct Pacing {
    rebase: bool,
    catch_up: bool,
    late_waits: bool,
    adaptive: bool,
}

#[derive(Debug)]
struct Plan {
    tick: u64,
    poll: bool,
    hr: HRESULT,
    target: Duration,
    planned: Duration,
    /// Portion of the planned wait added by the adaptive pacer.
    extra: Duration,
}

// Only flip-only mode needs a second counter. Hitch reports always keep
// the entire native wait, also used directly by latency tracking in the default mode.
static FLIP_WAIT_US: AtomicU64 = AtomicU64::new(0);

#[allow(dead_code)]
pub(crate) fn take_paced_us(native_us: u64) -> u64 {
    CapEvents::current().drain(native_us, &FLIP_WAIT_US)
}

/// `OCHIN_FRAME_FLIP_CAP_ONLY=trace` attributes each nonzero contribution
/// without changing that total. With `1`, only a successful flip supplies
/// evidence of a cap. Neither mode changes a wait or a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CapEvents {
    All,
    Trace,
    FlipOnly,
}

impl CapEvents {
    fn parse(value: Option<&str>) -> Self {
        if opt_in(value) {
            Self::FlipOnly
        } else if value.is_some_and(|s| s.trim().eq_ignore_ascii_case("trace")) {
            Self::Trace
        } else {
            Self::All
        }
    }

    fn current() -> Self {
        static MODE: OnceLock<CapEvents> = OnceLock::new();
        *MODE.get_or_init(|| {
            let mode = Self::parse(std::env::var("OCHIN_FRAME_FLIP_CAP_ONLY").ok().as_deref());
            if mode != Self::All {
                tracing::info!(?mode, "frame pacing: native cap wait attribution");
            }
            mode
        })
    }

    fn record(
        self,
        kind: u32,
        plan: &Plan,
        native_us: u64,
        hitch: impl FnOnce(u64),
        flips: &AtomicU64,
    ) {
        hitch(native_us);
        if self == Self::FlipOnly && self.credit(kind, plan, native_us) != 0 {
            flips.fetch_add(native_us, Ordering::Relaxed);
        }
    }

    fn drain(self, native_us: u64, flips: &AtomicU64) -> u64 {
        if self == Self::FlipOnly {
            flips.swap(0, Ordering::Relaxed)
        } else {
            native_us
        }
    }

    fn credit(self, kind: u32, plan: &Plan, native_us: u64) -> u64 {
        // A short timeout marks a call as a poll even if it blocked until the flip.
        if self == Self::FlipOnly && (kind != FLIP || plan.hr != S_OK) {
            0
        } else {
            native_us
        }
    }
}

impl Plan {
    /// Latency tracking interprets this as evidence of a native cap. For an
    /// extended wait, only count blocking before the original deadline.
    /// Preemption can consume that entire wait, and oversleep belongs to the hold.
    fn cap_wait_us(&self, blocked: Duration, late: Duration) -> u64 {
        let native = if self.extra.is_zero() {
            blocked
        } else {
            blocked.saturating_sub(late).saturating_sub(self.extra)
        };
        native.as_micros() as u64
    }

    // Use measured blocking, including oversleep, never the requested extension.
    fn wait_parts_us(&self, blocked: Duration, late: Duration) -> (u64, u64) {
        let native = self.cap_wait_us(blocked, late);
        (native, (blocked.as_micros() as u64).saturating_sub(native))
    }

    fn report_cap_wait(&self, kind: u32, blocked: Duration, late: Duration) {
        let (native_us, adaptive_us) = self.wait_parts_us(blocked, late);
        #[cfg(windows)]
        crate::host::note_adaptive_wait_us(adaptive_us);
        #[cfg(not(windows))]
        let _ = adaptive_us;
        if native_us == 0 {
            return;
        }
        let mode = CapEvents::current();
        mode.record(
            kind,
            self,
            native_us,
            |us| {
                #[cfg(windows)]
                crate::host::note_frame_wait_us(us);
                #[cfg(not(windows))]
                let _ = us;
            },
            &FLIP_WAIT_US,
        );
        if mode == CapEvents::Trace {
            tracing::info!(
                kind,
                poll = self.poll,
                hr = self.hr,
                tick = self.tick,
                frame_before = current(),
                blocked_us = blocked.as_micros() as u64,
                late_us = late.as_micros() as u64,
                extra_us = self.extra.as_micros() as u64,
                native_us,
                flip_only_us = CapEvents::FlipOnly.credit(kind, self, native_us),
                "frame pacing: native cap contribution"
            );
        }
    }

    // Keep the arrival/release pair private to this flip. Never wait on
    // another caller or hold CLOCK over a sleep or log.
    fn sample<'a>(
        &mut self,
        pacer: Option<&'a Mutex<framepace::Pacer>>,
        now: Instant,
        interval_us: u32,
        limit: Duration,
    ) -> Option<std::sync::MutexGuard<'a, framepace::Pacer>> {
        let mut pacer = pacer?.try_lock().ok()?;
        if let Some(hold) = pacer.arrived(now, interval_us) {
            self.hold(hold, limit);
        }
        Some(pacer)
    }

    /// The clock has already chosen the tick, HRESULT and any rebase.
    /// Only extend a successful wait, up to the caller's original deadline.
    /// Keep the target relative to the clock start captured *before* rebase.
    fn hold(&mut self, requested: Duration, limit: Duration) {
        let extra = requested.min(limit).saturating_sub(self.planned);
        if let Some(target) = self.target.checked_add(extra) {
            self.target = target;
            self.planned += extra;
            self.extra += extra;
        }
    }
}

fn plan(
    elapsed: Duration,
    interval: Duration,
    first: u64,
    last: u64,
    limit: Duration,
    pacing: Pacing,
) -> Option<Plan> {
    let after = last.checked_add(1)?;
    if interval.is_zero() {
        return Some(Plan {
            tick: after,
            poll: false,
            hr: S_OK,
            target: elapsed,
            planned: Duration::ZERO,
            extra: Duration::ZERO,
        });
    }
    let period = interval.as_nanos().max(1);
    let poll = limit < interval;
    let next = first
        .checked_add(u64::try_from(elapsed.as_nanos() / period).ok()?)?
        .checked_add(1)?
        .max(after);
    let at = u128::from(next - first).checked_mul(period)?;
    let remaining = at.saturating_sub(elapsed.as_nanos());
    // By default even a missed tick requires enough time to reach the next one
    // (unless OCHIN_LATE_WAITS=1 sleeps on to the next tick).
    // Opted-in polls (OCHIN_FRAME_CATCH_UP=1) can take the latest passed tick
    // once, skipping any backlog.
    let (tick, hr, planned) = if !pacing.late_waits
        && next > after
        && (pacing.catch_up || limit.as_nanos() >= remaining)
    {
        (next - 1, S_OK, Duration::ZERO)
    } else if remaining > limit.as_nanos() {
        (next, TIMEOUT, limit)
    } else {
        (
            next,
            S_OK,
            Duration::from_nanos(u64::try_from(remaining).ok()?),
        )
    };
    Some(Plan {
        tick,
        poll,
        hr,
        target: elapsed.checked_add(planned)?,
        planned,
        extra: Duration::ZERO,
    })
}

impl Clock {
    /// Move only this wait's rebase to the held deadline. A concurrent
    /// wait may already have rebased the same event again.
    fn finish_hold(&mut self, plan: &Plan, arrival: Instant) {
        if !plan.extra.is_zero()
            && self.first == plan.tick
            && self.start == arrival
            && let Some(release) = arrival.checked_add(plan.extra)
        {
            self.start = release;
        }
    }

    /// Adapted from `recompdev/tequila` cbae3eddce (GPL-3.0). A late frame
    /// returns immediately, then the next tick is a full interval away.
    fn plan_with_rebase(
        &mut self,
        now: Instant,
        interval: Duration,
        last: u64,
        limit: Duration,
        pacing: Pacing,
    ) -> Plan {
        let elapsed = now.saturating_duration_since(self.start);
        let Some(p) = plan(elapsed, interval, self.first, last, limit, pacing) else {
            return Plan {
                tick: last,
                poll: limit < interval,
                hr: TIMEOUT,
                target: elapsed,
                planned: Duration::ZERO,
                extra: Duration::ZERO,
            };
        };
        // Only the missed-tick branch succeeds with zero wait for non-zero intervals.
        if !interval.is_zero()
            && pacing.rebase
            && !p.poll
            && p.hr == S_OK
            && p.planned.is_zero()
        {
            self.start = now;
            self.first = p.tick;
        }
        p
    }
}

fn issues_token(kind: u32, hr: HRESULT, flags: u32) -> bool {
    kind == ORIGIN && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0)
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Each kind keeps its phase between missed blocking waits.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let limit = Duration::from_millis(u64::from(timeout_ms));
    let pacing = Pacing {
        rebase: flip_rebase(),
        catch_up: catch_up(),
        late_waits: late_waits(),
        adaptive: kind == FLIP && framepace::enabled(),
    };
    let index = (kind as usize).min(EVENT_KINDS - 1);
    let (start, interval, generation, mut plan, now, pacer) = {
        let mut clock = clock();
        let now = Instant::now();
        let previous = clock.last[index];
        let timer = clock.timer_at(now);
        let interval = timer.interval;
        let c = &mut timer.clocks[index];
        let start = c.start;
        let plan = c.plan_with_rebase(now, interval, previous, limit, pacing);
        let pacer = timer.flip_pacer(kind, &plan, pacing, kind == FLIP && fg_generating());
        (start, interval, timer.generation, plan, now, pacer)
    };
    let interval_us = interval.as_micros().min(u128::from(u32::MAX)) as u32;
    INTERVAL_US.store(interval_us, Ordering::Relaxed);
    let sample = plan.sample(pacer.as_deref(), now, interval_us, limit);
    // Preserve opt-in `OCHIN_STEADY=1` when adaptive pacing is not active on this flip.
    if sample.is_none() && kind != ORIGIN {
        if !interval.is_zero() && !plan.poll && plan.hr == S_OK && plan.planned.is_zero() {
            let steady_hold = steady::wait(limit);
            if !steady_hold.is_zero() {
                plan.hold(steady_hold, limit);
            }
        } else {
            steady::kept();
        }
    }
    let Plan {
        mut hr,
        target,
        planned,
        ..
    } = plan;
    let _called = crate::timeline::span("the title's frame wait");
    let (blocked, late) = if planned.is_zero() {
        (Duration::ZERO, Duration::ZERO)
    } else if let Some(deadline) = start.checked_add(target) {
        wait_for_deadline(deadline)
    } else {
        hr = TIMEOUT;
        (Duration::ZERO, Duration::ZERO)
    };
    if hr == S_OK {
        if let Some(mut pacer) = sample {
            pacer.released(Instant::now());
        }
        clock().complete(index, generation, &plan, now);
    }
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
    let wait_us = blocked.as_micros() as u64;
    plan.report_cap_wait(kind, blocked, late);
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait_us);
    }
    pace::waited(kind, timeout_ms, flags, hr, blocked);
    // A frame begun on a time-out takes no tick: its flip still does.
    if issues_token(kind, hr, flags) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        pace::begun();
        #[cfg(windows)]
        crate::chain::origin(crate::queue::presented());
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::debug!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick = plan.tick,
        planned_us = planned.as_micros() as u64,
        wait_us,
        late_us = late.as_micros() as u64,
        frame = current(),
        "frame wait"
    );
    hr
}

/// Frames slower than the title's clock, evened (`OCHIN_STEADY=1`, opt-in;
/// ported from `ReZOnGithub/VIctory-lap c22c6e67`, GPL-3.0).
mod steady {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    struct Steady {
        slot: Instant,
        length: f64,
        said: (Instant, u32, u32, f64),
    }

    static STEADY: Mutex<Option<Steady>> = Mutex::new(None);

    fn on() -> bool {
        #[cfg(all(windows, feature = "diagnostics"))]
        if let Some(on) = crate::ab::pick("OCHIN_STEADY") {
            return on;
        }
        // Opt-in (`OCHIN_STEADY=1`): off by default because adaptive flip pacing
        // (`OCHIN_FRAME_PACING`) and FSR 3 / DLSS-G pacing already handle pacing.
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("OCHIN_STEADY").is_some_and(|v| v == "1"))
    }

    pub(super) fn kept() {
        if let Ok(mut steady) = STEADY.try_lock() {
            *steady = None;
        }
    }

    pub(super) fn wait(limit: Duration) -> Duration {
        if !on() {
            kept();
            return Duration::ZERO;
        }
        let now = Instant::now();
        let mut steady = STEADY.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = steady.as_mut() else {
            *steady = Some(Steady {
                slot: now,
                length: 0.0,
                said: (now, 0, 0, 0.0),
            });
            return Duration::ZERO;
        };
        let since = (now - s.slot).as_secs_f64() * 1e3;
        if s.length == 0.0 || since > 250.0 {
            s.length = if s.length == 0.0 {
                since.clamp(17.0, 100.0)
            } else {
                s.length
            };
            s.slot = now;
            return Duration::ZERO;
        }
        let early = s.length - since;
        s.said.1 += 1;
        let wait = if early > 0.0 {
            s.slot += Duration::from_secs_f64(s.length / 1e3);
            s.length -= ((early - 9.0) * 0.03).clamp(0.01, 0.5);
            s.said.3 += early;
            Duration::from_secs_f64(early / 1e3)
        } else {
            s.slot = now;
            s.length += (0.3 - early * 0.05).min(1.5);
            s.said.2 += 1;
            Duration::ZERO
        };
        s.length = s.length.clamp(17.0, 120.0);
        if now - s.said.0 >= Duration::from_secs(5) {
            tracing::info!(
                frames = s.said.1,
                late = s.said.2,
                waited_ms_a_frame = format_args!("{:.1}", s.said.3 / f64::from(s.said.1.max(1))),
                slot_ms = format_args!("{:.1}", s.length),
                "steady frames: flip waits paced to scene length (OCHIN_STEADY)"
            );
            s.said = (now, 0, 0, 0.0);
        }
        wait.min(limit)
    }
}

/// How even the frames are (`OCHIN_TIMER_LOG=1`): the times between frame
/// beginnings, logged every 5 s by bands, with the pairs of a short frame
/// next to a long one (a 16/33 alternation shows as many of them), and
/// the frame waits by kind, time-out and how they ended.
mod pace {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Upper edges of the bands, in milliseconds (the last band is open).
    const BANDS: [f64; 6] = [12.0, 20.0, 28.0, 38.0, 55.0, 70.0];

    struct Stats {
        since: Instant,
        last: Option<Instant>,
        last_ms: f64,
        bands: [u32; 7],
        sum_ms: f64,
        max_ms: f64,
        n: u32,
        alternations: u32,
    }

    static STATS: Mutex<Option<Stats>> = Mutex::new(None);

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("OCHIN_TIMER_LOG").is_ok_and(|v| v.trim() == "1"))
    }

    /// Waits of the last 5 s by kind, time-out, flags and how they ended:
    /// (kind, timeout_ms, flags, ended) with their count and sleep.
    struct Waits {
        since: Instant,
        by: Vec<((u32, u32, u32, &'static str), u32, Duration)>,
    }

    static WAITS: Mutex<Option<Waits>> = Mutex::new(None);

    /// A frame wait ended (`slept`: how long it slept).
    pub(super) fn waited(
        kind: u32,
        timeout_ms: u32,
        flags: u32,
        hr: super::HRESULT,
        slept: Duration,
    ) {
        if !on() {
            return;
        }
        let ended = match (hr == super::TIMEOUT, slept.is_zero()) {
            (true, _) => "timed out",
            (false, true) => "at once",
            (false, false) => "slept to the tick",
        };
        let key = (kind, timeout_ms, flags, ended);
        let now = Instant::now();
        let mut waits = WAITS.lock().unwrap_or_else(|e| e.into_inner());
        let w = waits.get_or_insert_with(|| Waits {
            since: now,
            by: Vec::new(),
        });
        match w.by.iter_mut().find(|(k, ..)| *k == key) {
            Some((_, n, sum)) => {
                *n += 1;
                *sum += slept;
            }
            None => w.by.push((key, 1, slept)),
        }
        if now - w.since >= Duration::from_secs(5) {
            let list = w
                .by
                .iter()
                .map(|((kind, timeout_ms, flags, ended), n, sum)| {
                    format!(
                        "kind {kind} time-out {timeout_ms} ms flags {flags:#x} {ended}: {n}, {:.1} ms slept",
                        sum.as_secs_f64() * 1e3
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            tracing::info!("frame waits in the last 5 s: {list}");
            w.since = now;
            w.by.clear();
        }
    }

    pub(super) fn begun() {
        if !on() {
            return;
        }
        let now = Instant::now();
        let mut stats = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let s = stats.get_or_insert_with(|| Stats {
            since: now,
            last: None,
            last_ms: 0.0,
            bands: [0; 7],
            sum_ms: 0.0,
            max_ms: 0.0,
            n: 0,
            alternations: 0,
        });
        if let Some(last) = s.last.replace(now) {
            let ms = (now - last).as_secs_f64() * 1e3;
            let band = BANDS
                .iter()
                .position(|&edge| ms < edge)
                .unwrap_or(BANDS.len());
            s.bands[band] += 1;
            s.sum_ms += ms;
            s.max_ms = s.max_ms.max(ms);
            if s.n > 0 && (ms < 20.0 && s.last_ms > 28.0 || ms > 28.0 && s.last_ms < 20.0) {
                s.alternations += 1;
            }
            s.last_ms = ms;
            s.n += 1;
        }
        if now - s.since >= Duration::from_secs(5) && s.n > 0 {
            tracing::info!(
                frames = s.n,
                mean_ms = format_args!("{:.2}", s.sum_ms / f64::from(s.n)),
                max_ms = format_args!("{:.1}", s.max_ms),
                bands = ?s.bands,
                alternations = s.alternations,
                "frame pacing: times between frame beginnings (bands <12, <20, <28, <38, <55, <70, more ms)"
            );
            s.since = now;
            s.bands = [0; 7];
            s.sum_ms = 0.0;
            s.max_ms = 0.0;
            s.n = 0;
            s.alternations = 0;
        }
    }
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACED: Pacing = Pacing {
        rebase: true,
        catch_up: false,
        late_waits: false,
        adaptive: false,
    };
    const ADAPTIVE: Pacing = Pacing {
        adaptive: true,
        ..PACED
    };

    /// Complete a flip at its planned deadline without changing global clocks.
    fn flip(timer: &mut Timer, now: Instant, last: u64, limit: Duration, pacing: Pacing) -> Plan {
        flip_with_generation(timer, now, last, limit, pacing, false)
    }

    fn flip_with_generation(
        timer: &mut Timer,
        now: Instant,
        last: u64,
        limit: Duration,
        pacing: Pacing,
        generating: bool,
    ) -> Plan {
        let c = &mut timer.clocks[FLIP as usize];
        let start = c.start;
        let mut p = c.plan_with_rebase(now, timer.interval, last, limit, pacing);
        let pacer = timer.flip_pacer(FLIP, &p, pacing, generating);
        let interval_us = timer.interval.as_micros() as u32;
        if let Some(mut sample) = p.sample(pacer.as_deref(), now, interval_us, limit) {
            let release = start + p.target;
            assert_eq!(release, now + p.planned);
            assert!(release <= now + limit);
            sample.released(release);
        }
        timer.clocks[FLIP as usize].finish_hold(&p, now);
        p
    }

    #[test]
    fn the_switch_reads_milliseconds() {
        assert_eq!(parse_ms("16.667"), Some(Duration::from_micros(16_667)));
        assert_eq!(parse_ms(" 8.333 "), Some(Duration::from_micros(8_333)));
        assert_eq!(parse_ms("0"), Some(Duration::ZERO));
        assert_eq!(parse_ms("-1"), None);
        assert_eq!(parse_ms("1001"), None);
        assert_eq!(parse_ms("NaN"), None);
        assert_eq!(parse_ms("fast"), None);
    }

    #[test]
    fn few_draws_in_a_row_give_the_titles_interval_back() {
        let sixty = Duration::from_micros(16_667);
        assert_eq!(by_draws(0, sixty), sixty);
        assert_eq!(by_draws(FEW_IN_A_ROW - 1, sixty), sixty);
        assert_eq!(by_draws(FEW_IN_A_ROW, sixty), THIRTIETH);
        assert_eq!(by_draws(u64::MAX / 2, sixty), THIRTIETH);
        // Uncapped (0 or 1 ms): the videos still at 30.
        assert_eq!(by_draws(FEW_IN_A_ROW, Duration::ZERO), THIRTIETH);
        // An interval longer than the title's is kept.
        let twentieth = Duration::from_millis(50);
        assert_eq!(by_draws(FEW_IN_A_ROW, twentieth), twentieth);
    }

    #[test]
    fn waits_end_on_ticks_and_count_frames() {
        let null = std::ptr::null();
        assert_eq!(set_interval(null, null, 2_000, 1, 0), S_OK);
        let mut first = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut first), S_OK);
        let before = Instant::now();
        let mut second = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut second), S_OK);
        assert!(second > first);
        // At the tick, not at the time-out (a busy PC may wake it late).
        assert!(before.elapsed() <= Duration::from_millis(500));
        assert_eq!(wait(null, 0, 0, std::ptr::null(), 0, &mut second), TIMEOUT);
        // Tokens count frames, a frame started early on a time-out too.
        let mut early = 0;
        let flags = TOKEN_ON_TIMEOUT;
        assert_eq!(
            wait(null, 0, 0, std::ptr::null(), flags, &mut early),
            TIMEOUT
        );
        let mut next = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut next), S_OK);
        assert!(early == second + 1 && next == early + 1);
        assert!(clock().last[0] >= 2);

        // The title's loop (the clock is global, so in the same test): an
        // origin poll that times out (and starts the frame), then a
        // blocking flip wait. Each flip takes its own tick.
        assert_eq!(set_interval(null, null, 60_000, 3, 0), S_OK);
        let mut token = 0;
        let mut four = || -> Vec<u64> {
            (0..4)
                .map(|_| {
                    let _ = wait(null, 0, 0, std::ptr::null(), TOKEN_ON_TIMEOUT, &mut token);
                    assert_eq!(
                        wait(null, FLIP, u32::MAX, std::ptr::null(), 0, &mut token),
                        S_OK
                    );
                    clock().last[2]
                })
                .collect()
        };
        let mut flips = four();
        for _ in 0..10 {
            if flips.windows(2).all(|w| w[1] == w[0] + 1) {
                break;
            }
            flips = four();
        }
        assert!(flips.windows(2).all(|w| w[1] == w[0] + 1), "{flips:?}");
        // Even when a flip wait begins on the tick another just ended on.
        let next_flip = {
            let mut guard = clock();
            let now = Instant::now();
            let prev = guard.last[FLIP as usize];
            let timer = guard.timer_at(now);
            let interval = timer.interval;
            let c = &mut timer.clocks[FLIP as usize];
            c.plan_with_rebase(now, interval, prev, Duration::from_secs(1), PACED)
                .tick
        };
        assert!(next_flip > flips[3]);
    }

    #[test]
    fn disabled_pacing_matches_the_original_event_clock() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        for value in [Some("0"), Some("off"), Some("False"), Some(" no ")] {
            for rebase in [true, false] {
                let mut timer = Timer::new(start, SIXTIETH, SIXTIETH, 0);
                let mut original = timer.clocks[FLIP as usize];
                let mut last = 0;
                for i in 1..=200 {
                    let now = start + ms(i * 27 + (i % 2) * 9);
                    let limit = ms([0, 5, 17, 100][i as usize % 4]);
                    let base = Pacing {
                        rebase,
                        catch_up: i % 3 == 0,
                        ..PACED
                    };
                    let pacing = Pacing {
                        adaptive: framepace::parse(value),
                        ..base
                    };
                    let p = flip(&mut timer, now, last, limit, pacing);
                    let expected = original.plan_with_rebase(now, SIXTIETH, last, limit, base);
                    assert_eq!(
                        (p.tick, p.poll, p.hr, p.target, p.planned),
                        (
                            expected.tick,
                            expected.poll,
                            expected.hr,
                            expected.target,
                            expected.planned
                        )
                    );
                    let c = timer.clocks[FLIP as usize];
                    assert_eq!((c.start, c.first), (original.start, original.first));
                    assert!(timer.pacer.is_none());
                    if p.hr == S_OK {
                        last = p.tick;
                    }
                }
            }
        }
    }

    #[test]
    fn only_successful_blocking_flips_sample_the_pacer() {
        let ms = Duration::from_millis;
        let mut timer = Timer::new(Instant::now(), ms(10), ms(10), 0);
        for (kind, elapsed, last, limit, pacing) in [
            (ORIGIN, 1, 0, 10, ADAPTIVE),
            (1, 19, 0, 10, ADAPTIVE), // vblank
            (3, 19, 0, 10, ADAPTIVE), // shares the flip slot
            (
                FLIP,
                19,
                0,
                0,
                Pacing {
                    catch_up: true,
                    ..ADAPTIVE
                },
            ),
            (FLIP, 19, 0, 1, ADAPTIVE), // successful short poll
            (FLIP, 1, 2, 10, ADAPTIVE), // blocking time-out
        ] {
            let p = plan(ms(elapsed), timer.interval, 0, last, ms(limit), pacing).unwrap();
            assert!(timer.flip_pacer(kind, &p, pacing, false).is_none());
            assert!(timer.pacer.is_none());
        }
        for t in [1, 19] {
            let p = plan(ms(t), timer.interval, 0, 0, ms(10), ADAPTIVE).unwrap();
            assert!(timer.flip_pacer(FLIP, &p, ADAPTIVE, false).is_some());
        }
    }

    /// A disabled policy drops the history even when a caller still owns the previous flip.
    #[test]
    fn disabling_and_reenabling_starts_unheld() {
        let mut now = Instant::now();
        let mut timer = Timer::new(now, SIXTIETH, SIXTIETH, 0);
        let mut last = 0;
        let mut frames = |timer: &mut Timer, pacing, count| {
            let mut wait = Duration::ZERO;
            for _ in 0..count {
                now += Duration::from_millis(31);
                let p = flip(timer, now, last, Duration::from_millis(50), pacing);
                last = p.tick;
                wait = p.planned;
                now += wait;
            }
            wait
        };
        assert_eq!(frames(&mut timer, ADAPTIVE, 20), Duration::ZERO);
        assert_eq!(frames(&mut timer, ADAPTIVE, 20), Duration::from_micros(930));
        let old = timer.pacer.clone().unwrap();
        let mut old_sample = old.lock().unwrap();
        // A second caller cannot disturb the in-flight sample or wait on
        // its lock. The native clock still serves the event.
        assert_eq!(frames(&mut timer, ADAPTIVE, 1), Duration::ZERO);
        assert_eq!(frames(&mut timer, PACED, 1), Duration::ZERO);
        assert!(timer.pacer.is_none());
        assert_eq!(frames(&mut timer, ADAPTIVE, 20), Duration::ZERO);
        assert!(!Arc::ptr_eq(&old, timer.pacer.as_ref().unwrap()));
        old_sample.released(timer.clocks[FLIP as usize].start);
        assert_eq!(frames(&mut timer, ADAPTIVE, 20), Duration::from_micros(930));
    }

    #[test]
    fn generation_suspends_only_adaptive_holds_and_restarts_learning() {
        let mut now = Instant::now();
        let mut timer = Timer::new(now, SIXTIETH, SIXTIETH, 0);
        let mut last = 0;
        let ms = Duration::from_millis;
        let mut step = |timer: &mut Timer, gap, generating| {
            now += ms(gap);
            let p = flip_with_generation(timer, now, last, ms(60), ADAPTIVE, generating);
            last = p.tick;
            now += p.planned;
            p
        };
        for _ in 0..40 {
            step(&mut timer, 31, false);
        }
        assert!(!step(&mut timer, 31, false).extra.is_zero());
        let old = timer.pacer.clone().unwrap();
        assert_eq!(step(&mut timer, 31, true).planned, Duration::ZERO);
        assert!(timer.pacer.is_none());
        let native = step(&mut timer, 2, true);
        assert!(native.planned > Duration::ZERO && native.extra.is_zero());
        for _ in 0..30 {
            assert!(step(&mut timer, 20, false).extra.is_zero());
        }
        assert!(!Arc::ptr_eq(&old, timer.pacer.as_ref().unwrap()));
        for _ in 0..5 {
            step(&mut timer, 20, false);
        }
        assert_eq!(
            step(&mut timer, 20, false).extra,
            Duration::from_micros(600)
        );
    }

    #[test]
    fn only_an_effective_cap_change_discards_the_flip_history() {
        let start = Instant::now();
        let mut clock = FrameClock {
            timer: Some(Timer::new(start, SIXTIETH, SIXTIETH, 0)),
            last: [0; EVENT_KINDS],
        };
        let timer = clock.timer.as_mut().unwrap();
        let mut now = start;
        let mut tick = 0;
        for _ in 0..40 {
            now += Duration::from_millis(31);
            let p = flip(timer, now, tick, SIXTIETH, ADAPTIVE);
            tick = p.tick;
            now += p.planned;
        }
        let old = timer.pacer.clone().unwrap();
        let mut pending = old.lock().unwrap();
        assert!(pending.arrived(now + SIXTIETH, 16_667).unwrap() > Duration::ZERO);
        clock.apply_interval(SIXTIETH, SIXTIETH);
        assert!(Arc::ptr_eq(
            &old,
            clock.timer.as_ref().unwrap().pacer.as_ref().unwrap()
        ));
        for cap in [THIRTIETH, SIXTIETH] {
            clock.apply_interval(cap, cap);
            assert!(clock.timer.as_ref().unwrap().pacer.is_none());
        }
        let timer = clock.timer.as_mut().unwrap();
        let c = timer.clocks[FLIP as usize];
        let resumed = c.start + Duration::from_millis(18);
        let p = flip(timer, resumed, c.first, SIXTIETH, ADAPTIVE);
        assert_eq!(p.planned, Duration::ZERO);
        pending.released(now + Duration::from_millis(32));
        let p = flip(
            timer,
            resumed + Duration::from_millis(18),
            p.tick,
            SIXTIETH,
            ADAPTIVE,
        );
        assert_eq!(p.planned, Duration::ZERO);
    }

    #[test]
    fn adaptive_hold_does_not_count_as_a_native_cap_wait_for_reflex() {
        let ms = Duration::from_millis;
        let mut missed = plan(ms(29), ms(10), 0, 0, ms(12), ADAPTIVE).unwrap();
        assert_eq!((missed.hr, missed.planned), (S_OK, Duration::ZERO));
        missed.hold(ms(4), ms(12));
        assert_eq!(missed.planned, ms(4));
        assert_eq!(missed.wait_parts_us(ms(5), ms(1)), (0, 5_000));
        let mut early = plan(ms(7), ms(10), 0, 0, ms(12), ADAPTIVE).unwrap();
        assert_eq!(early.wait_parts_us(ms(4), ms(1)), (4_000, 0));
        early.hold(ms(8), ms(12));
        // One millisecond of preemption leaves two of the original three to block.
        assert_eq!(early.wait_parts_us(ms(8), ms(1)), (2_000, 6_000));
    }

    #[test]
    fn flip_only_cap_attribution_is_independent_of_the_timer_and_pacer() {
        use CapEvents::*;
        for value in [None, Some("0"), Some("off"), Some(""), Some("unknown")] {
            assert_eq!(CapEvents::parse(value), All);
        }
        assert_eq!(CapEvents::parse(Some("Trace ")), Trace);
        assert_eq!(CapEvents::parse(Some("1")), FlipOnly);
        let ms = Duration::from_millis;
        for policy in [PACED, ADAPTIVE] {
            let native = plan(ms(7), ms(10), 0, 0, ms(10), policy).unwrap();
            let poll = plan(ms(7), ms(10), 0, 0, ms(3), policy).unwrap();
            let timeout = plan(ms(1), ms(10), 0, 2, ms(10), policy).unwrap();
            assert_eq!((native.hr, native.poll), (S_OK, false));
            assert_eq!((poll.hr, poll.poll), (S_OK, true));
            assert_eq!((timeout.hr, timeout.poll), (TIMEOUT, false));
            for p in [&native, &poll, &timeout] {
                let us = p.cap_wait_us(p.planned, Duration::ZERO);
                assert!(us >= 2_000);
                for kind in [ORIGIN, 1, FLIP, 3, u32::MAX] {
                    assert_eq!(All.credit(kind, p, us), us);
                    assert_eq!(Trace.credit(kind, p, us), us);
                    let expected = if kind == FLIP && p.hr == S_OK { us } else { 0 };
                    assert_eq!(FlipOnly.credit(kind, p, us), expected);
                }
            }
        }
    }

    #[test]
    fn short_timeout_flip_counts_for_reflex_without_filtering_hitch_waits() {
        let ms = Duration::from_millis;
        let p = plan(ms(30), ms(33), 0, 0, ms(5), PACED).unwrap();
        assert_eq!((p.poll, p.hr, p.planned), (true, S_OK, ms(3)));
        for mode in [CapEvents::All, CapEvents::Trace, CapEvents::FlipOnly] {
            let flips = AtomicU64::new(0);
            let mut hitch = 0;
            for kind in [ORIGIN, FLIP] {
                mode.record(
                    kind,
                    &p,
                    p.cap_wait_us(p.planned, Duration::ZERO),
                    |us| hitch += us,
                    &flips,
                );
            }
            assert_eq!(hitch, 6_000);
            assert_eq!(
                mode.drain(hitch, &flips),
                if mode == CapEvents::FlipOnly {
                    3_000
                } else {
                    6_000
                }
            );
            assert_eq!(mode.drain(0, &flips), 0);
        }
    }

    #[test]
    fn extended_flips_can_still_contain_native_cap_time() {
        let us = Duration::from_micros;
        let mut p = plan(us(5_333), us(8_333), 0, 0, us(30_000), ADAPTIVE).unwrap();
        p.hold(us(20_000), us(30_000));
        assert_eq!((p.planned, p.extra), (us(20_000), us(17_000)));
        for (blocked, late, native) in [
            (20_500, 500, 3_000),
            (19_400, 400, 2_000),
            (16_000, 0, 0),
        ] {
            let measured = p.cap_wait_us(us(blocked), us(late));
            for mode in [CapEvents::All, CapEvents::Trace, CapEvents::FlipOnly] {
                assert_eq!(mode.credit(FLIP, &p, measured), native);
            }
        }
    }

    #[test]
    fn in_flight_flip_cannot_publish_across_a_cap_restart() {
        let ms = Duration::from_millis;
        let index = FLIP as usize;
        let start = Instant::now();
        let mut clock = FrameClock {
            timer: Some(Timer::new(start, SIXTIETH, SIXTIETH, 0)),
            last: [0; EVENT_KINDS],
        };
        let timer = clock.timer.as_mut().unwrap();
        let generation = timer.generation;
        let now = start + ms(91);
        let mut pending = timer.clocks[index].plan_with_rebase(now, SIXTIETH, 0, ms(20), ADAPTIVE);
        pending.hold(ms(5), ms(20));
        assert_eq!(pending.tick, 5);
        clock.restart(ms(10), ms(10));
        let timer = clock.timer.as_mut().unwrap();
        let current = timer.generation;
        let arrival = timer.clocks[index].start + ms(1);
        let next = timer.clocks[index].plan_with_rebase(arrival, ms(10), 0, ms(10), PACED);
        clock.complete(index, current, &next, arrival);
        assert_eq!(clock.last[index], 1);
        clock.complete(index, generation, &pending, now);
        assert_eq!(clock.last[index], 1);
    }

    #[test]
    fn a_hold_respects_the_original_timeout_tick_and_rebase() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        for rebase in [true, false] {
            let mut clock = FrameClock {
                timer: Some(Timer::new(start, ms(10), ms(10), 0)),
                ..Default::default()
            };
            let index = FLIP as usize;
            let c = &mut clock.timer_at(start).clocks[index];
            let now = start + ms(29);
            let mut p = c.plan_with_rebase(
                now,
                ms(10),
                0,
                ms(12),
                Pacing {
                    rebase,
                    ..ADAPTIVE
                },
            );
            assert_eq!(p.planned, Duration::ZERO);
            p.hold(ms(40), ms(12));
            assert_eq!(
                (p.tick, p.hr, p.planned, start + p.target),
                (2, S_OK, ms(12), now + ms(12))
            );
            let release = now + p.planned;
            clock.complete(index, 0, &p, now);
            let c = &mut clock.timer_at(release).clocks[index];
            assert_eq!(
                (c.first, c.start),
                if rebase { (2, release) } else { (0, start) }
            );
            if rebase {
                let next = c.plan_with_rebase(release + ms(2), ms(10), p.tick, ms(10), PACED);
                assert_eq!(
                    (next.tick, next.planned, c.start + next.target),
                    (3, ms(8), release + ms(10))
                );
            }
            // A caller preempted between planning and sleeping has only
            // three milliseconds left, including the spin tail.
            let time = std::cell::Cell::new(now + ms(9));
            let (blocked, late) = wait_until(
                start + p.target,
                || {
                    let t = time.get();
                    time.set(t + Duration::from_micros(1));
                    t
                },
                |d| time.set(time.get() + d),
            );
            assert_eq!((blocked, late), (ms(3), Duration::ZERO));
        }
        let mut p = plan(ms(1), ms(10), 0, 0, ms(10), ADAPTIVE).unwrap();
        p.hold(ms(2), ms(10)); // never shorten the title's own wait
        assert_eq!((p.planned, p.target), (ms(9), ms(10)));
    }

    #[test]
    fn alternating_producer_times_converge_without_drift() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut timer = Timer::new(start, SIXTIETH, SIXTIETH, 0);
        let (mut took, mut released, mut last) = (start, start, 0);
        let mut gaps = Vec::new();
        // The next frame is produced while submit processes this one. An
        // 18/36 ms producer averages 27 ms, with 12 ms of submit work.
        for i in 0..2_400 {
            took = released.max(took + ms([18, 36][i % 2]));
            let now = took + ms(12);
            let p = flip(&mut timer, now, last, ms(100), ADAPTIVE);
            assert_eq!(p.hr, S_OK);
            last = p.tick;
            let next = now + p.planned;
            gaps.push((next - released).as_micros() as u32);
            released = next;
        }
        assert_eq!(&gaps[1..5], &[36_000, 18_000, 36_000, 18_000]);
        for window in gaps[300..].chunks_exact(300) {
            let mean = window.iter().sum::<u32>() / window.len() as u32;
            let mut steps: Vec<_> = window.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
            steps.sort_unstable();
            let p95 = steps[steps.len() * 95 / 100];
            assert!((27_000..28_350).contains(&mean), "mean {mean} us");
            assert!(p95 < 4_000, "p95 {p95} us");
            let worst = *steps.last().unwrap();
            assert!(worst < 10_000, "worst step {worst} us");
        }
    }

    #[test]
    fn timer_opt_in_and_relative_deadlines_are_bounded() {
        for value in [None, Some(""), Some("0"), Some("off"), Some("2"), Some("invalid")] {
            assert!(!opt_in(value));
        }
        for value in ["1", " ON ", "TrUe", "yes"] {
            assert!(opt_in(Some(value)));
        }
        assert_eq!(timer_request(Duration::ZERO), None);
        for (ns, ticks) in [(1, -1), (99, -1), (100, -1), (101, -2), (999_999, -10_000)] {
            assert_eq!(timer_request(Duration::from_nanos(ns)), Some((ticks, 50)));
        }
        assert_eq!(
            timer_request(Duration::from_micros(7_733)),
            Some((-77_330, 57))
        );
        assert_eq!(
            timer_request(Duration::from_millis(u64::from(u32::MAX) - 50)),
            None
        );
        assert_eq!(timer_request(Duration::MAX), None);
    }

    #[test]
    fn a_waitable_timer_uses_the_original_deadline_and_measures_overshoot() {
        let epoch = Instant::now();
        let us = Duration::from_micros;
        let deadline = epoch + us(8_333);
        for (jitter, late) in [(0, 0), (300, 0), (600, 0), (850, 250)] {
            let time = std::cell::Cell::new(epoch);
            let now = || {
                let t = time.get();
                time.set(t + us(1));
                t
            };
            let precise = |wake: Instant| {
                assert_eq!(wake, deadline - TIMER_MARGIN);
                time.set(wake + us(jitter));
                true
            };
            let actual = wait_with_timer(deadline, now, |_| unreachable!(), Some(precise));
            assert_eq!(actual, (us(8_333 + late), us(late)));
        }
    }

    #[test]
    fn failed_or_unavailable_timer_only_sleeps_for_the_remaining_slack() {
        let epoch = Instant::now();
        let us = Duration::from_micros;
        let deadline = epoch + us(8_000);
        for (spent, fallback) in [
            (0, 6_500),
            (2_000, 4_500),
            (6_500, 0),
            (7_900, 0),
            (8_700, 0),
        ] {
            let time = std::cell::Cell::new(epoch);
            let now = || {
                let t = time.get();
                if t < deadline {
                    time.set(t + us(1));
                }
                t
            };
            let failed = |_: Instant| {
                time.set(epoch + us(spent));
                false
            };
            let mut slept = None;
            let sleep = |d: Duration| {
                slept = Some(d);
                time.set(time.get() + d);
            };
            let actual = wait_with_timer(deadline, now, sleep, Some(failed));
            assert_eq!(slept, (fallback != 0).then_some(us(fallback)));
            assert_eq!(
                actual,
                (us(spent.max(8_000)), us(spent.saturating_sub(8_000)))
            );
        }
    }

    #[test]
    fn short_or_expired_waits_never_open_or_arm_a_timer() {
        let epoch = Instant::now();
        let us = Duration::from_micros;
        for offset in [0, 1, 600, 900] {
            let mut t = epoch + us(offset);
            let now = || {
                let instant = t;
                t += us(1);
                instant
            };
            let actual = wait_with_timer(
                epoch + TIMER_MARGIN,
                now,
                |_| unreachable!(),
                Some(|_| unreachable!()),
            );
            assert_eq!(
                actual,
                (
                    TIMER_MARGIN.saturating_sub(us(offset)),
                    us(offset).saturating_sub(TIMER_MARGIN)
                )
            );
        }
    }

    #[test]
    fn deadlines_survive_preemption_and_coarse_overshoot() {
        let epoch = Instant::now();
        let us = Duration::from_micros;
        for (limit, delay, blocked, hr) in [
            (16000, 0, 8000, S_OK),
            (16000, 2000, 6000, S_OK),
            (16000, 6900, 1100, S_OK),
            (16000, 10000, 0, S_OK),
            (3000, 1000, 2000, TIMEOUT),
            (3000, 9000, 0, TIMEOUT),
            (8000, 0, 8000, S_OK),
        ] {
            let p = plan(us(8000), us(16000), 0, 0, us(limit), PACED).unwrap();
            assert_eq!(p.hr, hr);
            let now = std::cell::Cell::new(epoch + us(8000 + delay));
            let (actual, late) = wait_until(
                epoch + p.target,
                || {
                    let t = now.get();
                    now.set(t + us(1));
                    t
                },
                |d| now.set(now.get() + d),
            );
            assert_eq!(actual, us(blocked));
            assert_eq!(late, us(delay).saturating_sub(p.planned));
        }
        let time = std::cell::Cell::new(epoch);
        assert_eq!(
            wait_until(
                epoch + us(8000),
                || time.get(),
                |d| time.set(epoch + d + us(2000))
            ),
            (us(8500), us(500))
        );
    }

    #[test]
    fn sleep_spin_split_keeps_zero_overhead_and_caps_spin_tail_at_1500us() {
        assert_eq!(
            sleep_spin_split(Duration::ZERO),
            (Duration::ZERO, Duration::ZERO)
        );
        assert_eq!(
            sleep_spin_split(Duration::from_micros(500)),
            (Duration::ZERO, Duration::from_micros(500))
        );
        assert_eq!(
            sleep_spin_split(Duration::from_micros(1500)),
            (Duration::ZERO, Duration::from_micros(1500))
        );
        assert_eq!(
            sleep_spin_split(Duration::from_micros(1501)),
            (Duration::from_micros(1), Duration::from_micros(1500))
        );
        assert_eq!(
            sleep_spin_split(SIXTIETH),
            (Duration::from_micros(16_667 - 1500), Duration::from_micros(1500))
        );
    }

    #[test]
    fn fg_pace_parse_and_follow_smooths_and_recovers_from_cold_stall() {
        use super::fg_pace::{Follow, Mode, follow_rules::*, parse_mode};
        assert_eq!(parse_mode(None), Mode::Auto);
        assert_eq!(parse_mode(Some("")), Mode::Auto);
        assert_eq!(parse_mode(Some("auto")), Mode::Auto);
        assert_eq!(parse_mode(Some("0")), Mode::Off);
        assert_eq!(parse_mode(Some("off")), Mode::Off);
        assert_eq!(parse_mode(Some("20")), Mode::Fixed(50_000));
        assert_eq!(parse_mode(Some("16.5")), Mode::Fixed(60_606));

        // First steady window holds frames 6 % under their median rate.
        let mut f = Follow::default();
        f.next(40_000);
        assert_eq!(f.limit, 42_400);

        // Cold-start stall: a stall before any `best` is recorded
        // must not leave the followed limit crawling back for 40+ windows.
        for menus in 0..=10 {
            let start = [vec![17_000; menus], vec![150_000]].concat();
            let mut g = Follow::default();
            for &median in &start {
                g.next(median);
            }
            assert_eq!(g.limit, SLOWEST_US);
            assert_eq!(g.best, 0);
            let mut windows = 0;
            while g.limit > 45_000 && windows < 40 {
                g.next(g.limit.max(38_000));
                windows += 1;
            }
            assert!(
                windows <= 10,
                "{windows} windows to climb back after {start:?}"
            );
        }
    }
}

/// Adaptive frame-generation pacer (`OCHIN_FG_PACE=auto|<fps>|0`).
///
/// Ported from `ProjectLeonida/mandy` PR #3062 (`Follow`) and PR #3278
/// (cold-stall recovery, GPL-3.0), adapted to pace `frame.rs`'s host clock so
/// both AMD FSR 3 Frame Generation (RTX 20/30/40/50) and DLSS-G receive evenly
/// spaced rendered frames instead of uncapped alternating 30/70 ms bursts.
pub(crate) mod fg_pace {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Mode {
        Auto,
        Fixed(u32),
        Off,
    }

    pub(super) fn parse_mode(raw: Option<&str>) -> Mode {
        let Some(v) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Mode::Auto;
        };
        if v.eq_ignore_ascii_case("auto") {
            return Mode::Auto;
        }
        if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v == "0" {
            return Mode::Off;
        }
        match v.parse::<f64>() {
            Ok(fps) if fps.is_finite() && fps > 0.0 => {
                Mode::Fixed((1_000_000.0 / fps.clamp(1.0, 1000.0)).round() as u32)
            }
            _ => {
                tracing::warn!(
                    value = v,
                    "OCHIN_FG_PACE is neither auto, 0/off, nor a positive FPS; keeping auto"
                );
                Mode::Auto
            }
        }
    }

    fn mode() -> Mode {
        static MODE: OnceLock<Mode> = OnceLock::new();
        *MODE.get_or_init(|| parse_mode(std::env::var("OCHIN_FG_PACE").ok().as_deref()))
    }

    pub(super) mod follow_rules {
        pub(super) const HEADROOM: f64 = 1.06;
        pub(super) const AT_LIMIT: f64 = 1.03;
        pub(super) const PROBE_STEP: f64 = 0.05;
        pub(super) const PROBE_MOST: f64 = 0.4;
        pub(super) const FAR_FROM_BEST: f64 = 1.15;
        pub(super) const BEST_FLOOR: f64 = 1.2;
        pub(super) const BEST_RISE: f64 = 0.125;
        pub(super) const PROBE_AFTER: u32 = 3;
        pub(super) const BACKOFF: u32 = 10;
        pub(super) const KEEP: f64 = 0.03;
        pub(super) const FASTEST_US: u32 = 16_667;
        pub(in crate::frame) const SLOWEST_US: u32 = 100_000;
        pub(super) const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
        pub(super) const WINDOW_FRAMES: usize = 20;
    }

    #[derive(Default)]
    pub(super) struct Follow {
        pub(super) limit: u32,
        at_limit: u32,
        hold: u32,
        probed: bool,
        climb: u32,
        pub(super) best: u32,
        last: Option<Instant>,
        from: Option<Instant>,
        gaps: Vec<u32>,
    }

    impl Follow {
        fn reset(&mut self) {
            *self = Self::default();
        }

        fn present(&mut self, now: Instant) -> Option<u32> {
            use follow_rules::*;
            if let Some(last) = self.last.replace(now) {
                self.gaps.push(
                    now.duration_since(last)
                        .as_micros()
                        .min(u128::from(u32::MAX)) as u32,
                );
            }
            let from = *self.from.get_or_insert(now);
            if now.duration_since(from) < WINDOW || self.gaps.len() < WINDOW_FRAMES {
                return None;
            }
            self.from = Some(now);
            let mut gaps = std::mem::take(&mut self.gaps);
            gaps.sort_unstable();
            let median = gaps[gaps.len() / 2];
            let before = self.limit;
            self.next(median);
            (self.limit != before).then_some(self.limit)
        }

        pub(super) fn next(&mut self, median: u32) {
            use follow_rules::*;
            let clamp = |us: f64| (us.round() as u32).clamp(FASTEST_US, SLOWEST_US);
            let settle = clamp(f64::from(median) * HEADROOM);
            let far =
                self.best == 0 || f64::from(self.limit) > f64::from(self.best) * FAR_FROM_BEST;
            let mut new = self.limit;
            if self.limit == 0 {
                new = settle;
                (self.at_limit, self.probed) = (0, false);
            } else if f64::from(median) <= f64::from(self.limit) * AT_LIMIT {
                let held = self.probed;
                if held && far {
                    self.climb += 1;
                } else if !far {
                    self.climb = 0;
                }
                self.probed = false;
                self.at_limit += 1;
                self.hold = self.hold.saturating_sub(1);
                let after = if held && far { 1 } else { PROBE_AFTER };
                if self.at_limit >= after && self.hold == 0 {
                    let step =
                        (PROBE_STEP * f64::from(1u32 << self.climb.min(8))).min(PROBE_MOST);
                    new = clamp(f64::from(self.limit) * (1.0 - step));
                    (self.at_limit, self.probed) = (0, true);
                }
            } else {
                if self.probed && settle < SLOWEST_US {
                    self.hold = BACKOFF;
                }
                new = settle;
                (self.at_limit, self.probed, self.climb) = (0, false, 0);
            }
            if new == settle
                && f64::from(settle) > f64::from(FASTEST_US) * BEST_FLOOR
                && settle < SLOWEST_US
            {
                if self.best == 0 || settle < self.best {
                    self.best = settle;
                } else {
                    self.best += ((f64::from(settle - self.best)) * BEST_RISE).round() as u32;
                }
            }
            let moved = (f64::from(new) - f64::from(self.limit)).abs();
            if self.limit == 0 || moved > f64::from(self.limit) * KEEP {
                self.limit = new;
            } else {
                self.probed = false;
            }
        }
    }

    fn apply_limit_us(limit_us: u64) {
        let prev = FG_PACE_US.swap(limit_us, Ordering::Relaxed);
        if prev == limit_us {
            return;
        }
        let pace = Duration::from_micros(limit_us);
        let mut guard = clock();
        if let Some(timer) = guard.timer.as_ref() {
            let base = timer.base_interval;
            let effective = base.max(pace);
            if timer.interval != effective {
                guard.restart(effective, base);
            }
        }
        drop(guard);
        if limit_us == 0 {
            tracing::info!("fg pace: cleared (frame generation inactive)");
        } else {
            let fps = 1_000_000.0 / limit_us as f64;
            tracing::info!(
                limit_us,
                rendered_fps = format_args!("{fps:.1}"),
                "fg pace: pacing rendered frames for smooth frame generation (OCHIN_FG_PACE=0 disables)"
            );
        }
    }

    /// Called at every host present with `now` and whether frame generation
    /// (FSR 3 FG or DLSS-G) is actively generating frames.
    pub(crate) fn on_present(now: Instant, fg_on: bool) {
        set_fg_active(fg_on);
        match mode() {
            Mode::Off => {}
            Mode::Fixed(us) => apply_limit_us(if fg_on { u64::from(us) } else { 0 }),
            Mode::Auto => {
                static FOLLOW: Mutex<Follow> = Mutex::new(Follow {
                    limit: 0,
                    at_limit: 0,
                    hold: 0,
                    probed: false,
                    climb: 0,
                    best: 0,
                    last: None,
                    from: None,
                    gaps: Vec::new(),
                });
                let mut f = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
                if !fg_on {
                    if f.limit != 0 || f.last.is_some() {
                        f.reset();
                        drop(f);
                        apply_limit_us(0);
                    }
                    return;
                }
                let updated = f.present(now);
                drop(f);
                if let Some(us) = updated {
                    apply_limit_us(u64::from(us));
                }
            }
        }
    }
}
