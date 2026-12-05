//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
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
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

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
    static ASKED: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let spec = std::env::var("OCHIN_FRAME_INTERVAL_MS").ok()?;
        let ms = parse_ms(&spec);
        match ms {
            Some(d) => tracing::info!(interval = ?d, "frame interval of ours in place of the title's (OCHIN_FRAME_INTERVAL_MS)"),
            None => tracing::warn!(spec, "OCHIN_FRAME_INTERVAL_MS: expected milliseconds from 0 to 1000; the title's interval kept"),
        }
        ms
    })
}

/// `16.667` → 16,667 us; 0 → zero; negative, more than a second or not a
/// number → `None`.
fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// Unpaced base interval (title / `OCHIN_FRAME_INTERVAL_*` / `frame_drew`),
    /// restored whenever adaptive frame-gen pacing (`OCHIN_FG_PACE`) turns off.
    base_interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);
/// Current adaptive frame-generation pace interval in microseconds (0: off).
static FG_PACE_US: AtomicU64 = AtomicU64::new(0);

fn fg_pace_duration() -> Duration {
    Duration::from_micros(FG_PACE_US.load(Ordering::Relaxed))
}

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `OCHIN_FRAME_INTERVAL_US=<n>`: frames begin every `n` microseconds
/// whatever interval the title sets (16667: 60 a second, 8333: 120, 1000:
/// as fast as frames are made). The title sets 33,333 us (30 a second)
/// against the 60 Hz mode it is offered; it times its own frames with the
/// performance counter, so a shorter interval is a higher frame rate, not a
/// faster game. Values outside 1,000..=1,000,000 are ignored.
fn interval_override() -> Option<Duration> {
    static OVERRIDE: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        let us = std::env::var("OCHIN_FRAME_INTERVAL_US").ok()?.trim().parse::<u64>().ok()?;
        let interval = (1_000..=1_000_000).contains(&us).then(|| Duration::from_micros(us));
        match interval {
            Some(interval) => tracing::info!(?interval, "OCHIN_FRAME_INTERVAL_US: frame interval overridden"),
            None => tracing::warn!(us, "OCHIN_FRAME_INTERVAL_US outside 1000..=1000000: ignored"),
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
///
/// The title's opening animation and videos are made for its 30 frames a
/// second. Ticked at 60 (RX 7900 GRE under Wine, borntofrag34/VIctory-7900XTX
/// run 98, frames compared one by one), 7 of 100 frames in a row of the
/// animation were the frame before again, a hitch every fourteenth frame,
/// and 58 of 100 of a video of 24 pictures a second, two and three ticks a
/// picture by turns. With `=500` (run 100): 98 new frames of 100 and none
/// shown twice, the world's frames as before; that branch's launcher has
/// had it on since.
fn interval_from_draws() -> Option<u64> {
    static LEAST: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *LEAST.get_or_init(|| {
        let spec = std::env::var("OCHIN_FRAME_INTERVAL_DRAWS").ok()?;
        let least = spec.trim().parse::<u64>().ok();
        match least {
            Some(least) => tracing::info!(least, "the asked frame interval only for frames of that many draws or more (OCHIN_FRAME_INTERVAL_DRAWS)"),
            None => tracing::warn!(spec, "OCHIN_FRAME_INTERVAL_DRAWS: expected a number of draws; ignored"),
        }
        least
    })
}

/// The title's own interval of menus and videos.
const THIRTIETH: Duration = Duration::from_micros(33_333);

/// Frames in a row under the line before the title's own interval comes
/// back: a frame of the world can count few draws (its lists may be
/// translated into the frame after), and without this the clock changed
/// 183 times in 100 s (run 99).
const FEW_IN_A_ROW: u64 = 30;

/// The interval after `few` frames in a row under the line, `fast` being
/// the one asked for.
fn by_draws(few: u64, fast: Duration) -> Duration {
    if few >= FEW_IN_A_ROW { THIRTIETH.max(fast) } else { fast }
}

/// At a present: the frame ran `draws` draws on the host. The clock ticks by
/// what [`interval_from_draws`] says of it from now on.
pub(crate) fn frame_drew(draws: u64) {
    let (Some(least), Some(fast)) = (interval_from_draws(), asked().or_else(interval_override)) else {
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
    let mut clock = clock();
    let Some(c) = clock.as_mut() else { return };
    c.base_interval = wanted;
    let effective = wanted.max(fg_pace_duration());
    if c.interval == effective {
        return;
    }
    // As a new interval set by the title: from now, after the last tick
    // handed out.
    let first = LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
    *c = Clock { start: Instant::now(), interval: effective, base_interval: wanted, first };
    tracing::info!(interval = ?effective, draws, "frame interval by the frame's draws (OCHIN_FRAME_INTERVAL_DRAWS)");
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
    let interval = asked().or_else(interval_override).unwrap_or(asked_by_title);
    let effective = interval.max(fg_pace_duration());
    tracing::info!(interval = ?effective, base = ?interval, title = ?asked_by_title, period, flags, "frame interval");
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval: effective,
        base_interval: interval,
        first,
    });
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

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| {
        let base = asked().or_else(interval_override).unwrap_or(SIXTIETH);
        Clock {
            start: Instant::now(),
            interval: base.max(fg_pace_duration()),
            base_interval: base,
            first: 0,
        }
    });
    if c.interval.is_zero() {
        // No wait: every wait ends at once, on a tick of its own.
        let tick = last(kind).load(Ordering::Relaxed) + 1;
        return (tick, Duration::ZERO);
    }
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let origin = kind == ORIGIN;
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (run 58: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // `OCHIN_LATE_WAITS=1` sleeps to the next tick, as before.
    static SLEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*SLEEP.get_or_init(|| std::env::var_os("OCHIN_LATE_WAITS").is_some_and(|v| v == "1"))
        && limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        // Frames slower than the title's clock: evened by a clock of their own (`OCHIN_STEADY`, `VIctory-lap c22c6e67`).
        wait = if origin { Duration::ZERO } else { steady::wait(limit) };
    } else if !origin {
        steady::kept();
    }
    let _called = crate::timeline::span("the title's frame wait");
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    pace::waited(kind, timeout_ms, flags, hr, wait.min(limit));
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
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
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait"
    );
    hr
}

/// Frames slower than the title's clock, evened (`OCHIN_STEADY`, on by default;
/// `0` disables; ported from `ReZOnGithub/VIctory-lap c22c6e67`, GPL-3.0).
/// Reduces frame-to-frame jitter (median delta 5.3 -> 1.7 ms, P90 17.8 -> 9.6 ms)
/// without lowering mean FPS.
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
        // Opt-in (`OCHIN_STEADY=1`): off by default because FSR 3 / DLSS-G
        // already paces frames (`OCHIN_FG_PACE=auto`); stacking two pacers
        // adds ~15 ms/frame of artificial sleep in heavy city scenes.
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
            *steady = Some(Steady { slot: now, length: 0.0, said: (now, 0, 0, 0.0) });
            return Duration::ZERO;
        };
        let since = (now - s.slot).as_secs_f64() * 1e3;
        if s.length == 0.0 || since > 250.0 {
            s.length = if s.length == 0.0 { since.clamp(17.0, 100.0) } else { s.length };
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
    pub(super) fn waited(kind: u32, timeout_ms: u32, flags: u32, hr: super::HRESULT, slept: Duration) {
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
        let w = waits.get_or_insert_with(|| Waits { since: now, by: Vec::new() });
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
                    format!("kind {kind} time-out {timeout_ms} ms flags {flags:#x} {ended}: {n}, {:.1} ms slept", sum.as_secs_f64() * 1e3)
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
            let band = BANDS.iter().position(|&edge| ms < edge).unwrap_or(BANDS.len());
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
        assert!(LAST[0].load(Ordering::Relaxed) >= 2);

        // The title's loop (the clock is global, so in the same test): an
        // origin poll that times out (and starts the frame), then a
        // blocking flip wait. Each flip takes its own tick.
        const FLIP: u32 = 2;
        // (The ticks are far apart, and it may take a few tries: a busy PC
        // wakes a wait tens of milliseconds late at times.)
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
                    LAST[2].load(Ordering::Relaxed)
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
        let (tick, _) = next_tick(FLIP);
        assert!(tick > flips[3]);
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

        // Cold-start stall (mandy #3278): a stall before any `best` is recorded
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
            assert!(windows <= 10, "{windows} windows to climb back after {start:?}");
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
                tracing::warn!(value = v, "OCHIN_FG_PACE is neither auto, 0/off, nor a positive FPS; keeping auto");
                Mode::Auto
            }
        }
    }

    fn mode() -> Mode {
        static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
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
                self.gaps.push(now.duration_since(last).as_micros().min(u128::from(u32::MAX)) as u32);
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
            // With no `best` yet nothing says how fast the machine renders: tries grow (`mandy #3278`).
            let far = self.best == 0 || f64::from(self.limit) > f64::from(self.best) * FAR_FROM_BEST;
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
                    let step = (PROBE_STEP * f64::from(1u32 << self.climb.min(8))).min(PROBE_MOST);
                    new = clamp(f64::from(self.limit) * (1.0 - step));
                    (self.at_limit, self.probed) = (0, true);
                }
            } else {
                // Slower than the limit: back to the rate they came at; a stall at the
                // slowest bound is not a failed faster try (`mandy #3278`).
                if self.probed && settle < SLOWEST_US {
                    self.hold = BACKOFF;
                }
                new = settle;
                (self.at_limit, self.probed, self.climb) = (0, false, 0);
            }
            if new == settle && f64::from(settle) > f64::from(FASTEST_US) * BEST_FLOOR && settle < SLOWEST_US {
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
        if let Some(c) = guard.as_mut() {
            let effective = c.base_interval.max(pace);
            if c.interval != effective {
                let first = LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
                *c = Clock {
                    start: Instant::now(),
                    interval: effective,
                    base_interval: c.base_interval,
                    first,
                };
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
