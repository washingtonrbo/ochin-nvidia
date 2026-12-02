//! The window shown while shaders are preloaded (F1's PRELOAD SHADERS, and the preload a
//! start runs by itself): what step it is at, how far, about how long it still takes, and
//! two buttons: play now (the preload stops, what it made is kept, and the next preload
//! goes on from there) or quit.
//!
//! The work is `darner preload <folder> --all` in a process of its own, as before; this
//! reads the lines it prints (they still go to the console window too) and shows them as
//! a bar. `--all`: every pipeline the title created in earlier runs is made (some 84,000,
//! of which a run draws with about 2,000), not only the ones those runs drew with, so a
//! place seen for the first time has its pipelines made already.
//!
//! Drawn by hand with GDI in the project's colours, so it needs no manifest and no common
//! controls.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Instant;

/// How the preload ended.
pub(crate) enum Outcome {
    /// It ran to its end (or could not be started).
    Finished(std::io::Result<ExitStatus>),
    /// "Play now": stopped by the player; what was made is kept.
    PlayNow,
    /// The window was closed or "Quit" pressed: nothing is started.
    Quit,
}

/// The steps of a preload, as the window names them.
const STEPS: [&str; 3] = ["Translating shaders", "Building pipelines", "Storing them for loading"];

#[derive(Clone)]
struct Progress {
    /// 0 before the first line, then 1 to 3 ([`STEPS`]).
    step: usize,
    done: u64,
    total: u64,
    /// When the step's first count came, for the time left.
    since: Option<Instant>,
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress { step: 0, done: 0, total: 0, since: None });
/// The preload's process ended by itself.
static ENDED: AtomicBool = AtomicBool::new(false);
/// 0: nothing chosen; 1: play now; 2: quit.
static CHOICE: AtomicU8 = AtomicU8::new(0);
/// The button under the pointer: 0 none, 1 play now, 2 quit.
static HOVER: AtomicU8 = AtomicU8::new(0);

fn progress() -> Progress {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The number a line starts with, and the one after ` of `.
fn count_of(line: &str) -> Option<(u64, u64)> {
    let (done, rest) = line.split_once(" of ")?;
    let total: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((done.trim().parse().ok()?, total.parse().ok()?))
}

/// The number right before `word` in `line`.
fn number_before(line: &str, word: &str) -> Option<u64> {
    let before = &line[..line.find(word)?];
    let digits: String = before.trim_end().chars().rev().take_while(char::is_ascii_digit).collect();
    digits.chars().rev().collect::<String>().parse().ok()
}

/// What a line the preload printed says of its progress.
fn note(line: &str, p: &mut Progress) {
    let at = |step: usize, done: u64, total: u64, p: &mut Progress| {
        if p.step != step {
            p.since = None;
        }
        if p.since.is_none() && done > 0 {
            p.since = Some(Instant::now());
        }
        (p.step, p.done, p.total) = (step, done, total);
    };
    if let Some(rest) = line.split_once(" shaders in the cache, file ").map(|(_, r)| r) {
        if let Some((file, files)) = count_of(rest) {
            at(1, file, files, p);
        }
    } else if line.contains(" pipelines known, ") {
        at(2, 0, number_before(line, " to make").unwrap_or(0), p);
    } else if line.starts_with("host pipeline library: making ") || line.starts_with("into the pipeline library: ") {
        at(3, 0, number_before(line, " pipelines").unwrap_or(0), p);
    } else if let Some((done, total)) = count_of(line) {
        let library = line.contains(" in the library");
        if line.split_once(" of ").is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_digit())) {
            at(if library { 3 } else { 2 }, done, total, p);
        }
    }
}

/// `n` with a comma every three digits.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "about 32 min left" from the step's own pace, once there is enough of it to go by.
fn time_left(p: &Progress, now: Instant) -> Option<String> {
    let secs = now.duration_since(p.since?).as_secs_f64();
    if secs < 8.0 || p.done == 0 || p.total <= p.done {
        return None;
    }
    let left = secs * (p.total - p.done) as f64 / p.done as f64;
    Some(if left < 90.0 { "about a minute left".to_owned() } else { format!("about {:.0} min left", left / 60.0) })
}

/// The lines of the window for `p`: the step, and the count under the bar.
fn lines(p: &Progress, now: Instant) -> (String, String) {
    if p.step == 0 {
        return ("Getting started".to_owned(), "Reading what is already made".to_owned());
    }
    let step = format!("Step {} of {}: {}", p.step, STEPS.len(), STEPS[p.step - 1]);
    if p.total == 0 {
        return (step, "Counting".to_owned());
    }
    let what = if p.step == 1 { "files" } else { "pipelines" };
    let mut count = format!("{} of {} {what}  ({} %)", grouped(p.done), grouped(p.total), p.done * 100 / p.total);
    if let Some(left) = time_left(p, now) {
        count.push_str("  ");
        count.push_str(&left);
    }
    (step, count)
}

/// Runs the preload of `folder` with `program` and shows its window until it ends or the
/// player chooses. Without a window (none could be made) it runs to its end as before.
pub(crate) fn run(program: &Path, folder: &Path) -> Outcome {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Progress { step: 0, done: 0, total: 0, since: None };
    ENDED.store(false, Ordering::Relaxed);
    CHOICE.store(0, Ordering::Relaxed);
    let child = Command::new(program)
        .arg("preload")
        .arg(folder)
        .arg("--all")
        // Its own lines in this window; the start's log is the title's.
        .env_remove("OCHIN_LOG_FILE")
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return Outcome::Finished(Err(e)),
    };
    let reader = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                println!("{line}");
                note(&line, &mut PROGRESS.lock().unwrap_or_else(|e| e.into_inner()));
            }
            ENDED.store(true, Ordering::Relaxed);
        })
    });
    window::show();
    let choice = CHOICE.load(Ordering::Relaxed);
    if choice != 0 && !ENDED.load(Ordering::Relaxed) {
        // The preload makes pipelines in processes of its own: all of them go.
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let status = child.wait();
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    match choice {
        1 => Outcome::PlayNow,
        2 => Outcome::Quit,
        _ => Outcome::Finished(status),
    }
}

mod window {
    use super::{CHOICE, ENDED, HOVER, Ordering, lines, progress};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject,
        DrawTextW, EndPaint, FillRect, FrameRect, HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode,
        SetTextColor,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG, PostQuitMessage, RegisterClassExW,
        SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY,
        WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX,
        WS_SYSMENU,
    };

    /// The client area at 96 dots an inch.
    const SIZE: (i32, i32) = (600, 262);
    const MARGIN: i32 = 26;
    /// Play now and Quit, at 96 dots an inch: left, top, right, bottom.
    const PLAY: [i32; 4] = [SIZE.0 - MARGIN - 160, 204, SIZE.0 - MARGIN, 240];
    const QUIT: [i32; 4] = [SIZE.0 - MARGIN - 160 - 12 - 96, 204, SIZE.0 - MARGIN - 160 - 12, 240];
    const DT_LEFT: u32 = 0x0;
    const DT_CENTER: u32 = 0x1;
    const DT_VCENTER: u32 = 0x4;
    const DT_SINGLELINE: u32 = 0x20;
    const DT_NOPREFIX: u32 = 0x800;
    const VK_RETURN: usize = 0x0D;

    const fn rgb(r: u32, g: u32, b: u32) -> u32 {
        r | g << 8 | b << 16
    }
    const BACK: u32 = rgb(13, 20, 15);
    const TRACK: u32 = rgb(30, 42, 34);
    const GREEN: u32 = rgb(84, 210, 58);
    const GREEN_HOT: u32 = rgb(120, 232, 92);
    const WHITE: u32 = rgb(240, 246, 241);
    const SOFT: u32 = rgb(160, 182, 167);
    const DIM: u32 = rgb(122, 142, 128);
    const EDGE: u32 = rgb(70, 92, 76);
    const INK: u32 = rgb(8, 22, 10);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn dpi() -> i32 {
        // SAFETY: a plain query.
        (unsafe { GetDpiForSystem() } as i32).max(96)
    }

    fn scaled(v: i32) -> i32 {
        v * dpi() / 96
    }

    fn rect(at: [i32; 4]) -> RECT {
        RECT { left: scaled(at[0]), top: scaled(at[1]), right: scaled(at[2]), bottom: scaled(at[3]) }
    }

    /// The button at a point of the client area (pixels): 1 play now, 2 quit, 0 neither.
    fn button_at(x: i32, y: i32) -> u8 {
        let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if inside(rect(PLAY)) {
            1
        } else if inside(rect(QUIT)) {
            2
        } else {
            0
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn fill(dc: HDC, r: &RECT, colour: u32) {
        unsafe {
            let brush = CreateSolidBrush(colour);
            FillRect(dc, r, brush);
            DeleteObject(brush);
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn text(dc: HDC, what: &str, at: [i32; 4], size: i32, weight: i32, colour: u32, format: u32) {
        unsafe {
            let face = wide("Segoe UI");
            let font = CreateFontW(-scaled(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
            let old = SelectObject(dc, font);
            SetTextColor(dc, colour);
            let mut r = rect(at);
            let w = wide(what);
            DrawTextW(dc, w.as_ptr(), -1, &mut r, format | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, old);
            DeleteObject(font);
        }
    }

    /// # Safety
    /// `dc` is a device context the size of the client area.
    unsafe fn paint(dc: HDC, client: &RECT) {
        let p = progress();
        let (step, count) = lines(&p, Instant::now());
        let hover = HOVER.load(Ordering::Relaxed);
        unsafe {
            fill(dc, client, BACK);
            // A green line along the top, the project's colour.
            fill(dc, &RECT { left: 0, top: 0, right: client.right, bottom: scaled(3) }, GREEN);
            SetBkMode(dc, 1);
            let right = SIZE.0 - MARGIN;
            text(dc, "Preparing shaders", [MARGIN, 20, right, 52], 24, 600, WHITE, DT_LEFT);
            text(dc, &step, [MARGIN, 58, right, 80], 15, 400, SOFT, DT_LEFT);
            let bar = rect([MARGIN, 92, right, 104]);
            fill(dc, &bar, TRACK);
            if p.total > 0 {
                let width = i64::from(bar.right - bar.left) * p.done.min(p.total) as i64 / p.total as i64;
                fill(dc, &RECT { right: bar.left + width as i32, ..bar }, GREEN);
            }
            text(dc, &count, [MARGIN, 114, right, 136], 15, 400, WHITE, DT_LEFT);
            text(dc, "Built once, so the game does not stop to make them while you play.", [MARGIN, 150, right, 170], 13, 400, DIM, DT_LEFT);
            text(dc, "Play now keeps what is built; the rest is made as the game needs it.", [MARGIN, 170, right, 190], 13, 400, DIM, DT_LEFT);
            let play = rect(PLAY);
            fill(dc, &play, if hover == 1 { GREEN_HOT } else { GREEN });
            text(dc, "Play now", PLAY, 15, 600, INK, DT_CENTER | DT_VCENTER);
            let quit = rect(QUIT);
            if hover == 2 {
                fill(dc, &quit, TRACK);
            }
            let edge = CreateSolidBrush(EDGE);
            FrameRect(dc, &quit, edge);
            DeleteObject(edge);
            text(dc, "Quit", QUIT, 15, 400, SOFT, DT_CENTER | DT_VCENTER);
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let point = || ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
        unsafe {
            match message {
                WM_ERASEBKGND => return 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    // Drawn off screen and copied over, so nothing flickers.
                    let mem = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, client.right, client.bottom);
                    let old = SelectObject(mem, bitmap);
                    paint(mem, &client);
                    BitBlt(dc, 0, 0, client.right, client.bottom, mem, 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    DeleteObject(bitmap);
                    DeleteDC(mem);
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                WM_TIMER => {
                    if ENDED.load(Ordering::Relaxed) {
                        DestroyWindow(hwnd);
                    } else {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    return 0;
                }
                WM_MOUSEMOVE => {
                    let (x, y) = point();
                    let over = button_at(x, y);
                    if HOVER.swap(over, Ordering::Relaxed) != over {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    return 0;
                }
                WM_LBUTTONUP => {
                    let (x, y) = point();
                    let pressed = button_at(x, y);
                    if pressed != 0 {
                        CHOICE.store(pressed, Ordering::Relaxed);
                        DestroyWindow(hwnd);
                    }
                    return 0;
                }
                WM_KEYDOWN if wparam == VK_RETURN => {
                    CHOICE.store(1, Ordering::Relaxed);
                    DestroyWindow(hwnd);
                    return 0;
                }
                WM_CLOSE => {
                    CHOICE.store(2, Ordering::Relaxed);
                    DestroyWindow(hwnd);
                    return 0;
                }
                WM_DESTROY => {
                    KillTimer(hwnd, 1);
                    PostQuitMessage(0);
                    return 0;
                }
                _ => {}
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }

    /// Shows the window and returns once it is gone: the preload ended, or a choice was made.
    /// Without a window it waits for the preload's end.
    pub(super) fn show() {
        // SAFETY: a window of our own class on this thread, with its message loop.
        let made = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("OchinPreload");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                // The program's own icon (the first in its resources, `build.rs`).
                hIcon: LoadIconW(instance, 1 as *const u16),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT { left: 0, top: 0, right: scaled(SIZE.0), bottom: scaled(SIZE.1) };
            AdjustWindowRect(&mut r, style, 0);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2);
            let title = wide("Ochin | Nvidia");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                println!("(The preload's window could not be made: {}. It goes on here.)", std::io::Error::last_os_error());
            }
            if !hwnd.is_null() {
                SetTimer(hwnd, 1, 250, None);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            !hwnd.is_null()
        };
        if !made {
            while !ENDED.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(lines_in: &[&str]) -> Progress {
        let mut p = Progress { step: 0, done: 0, total: 0, since: None };
        for line in lines_in {
            note(line, &mut p);
        }
        p
    }

    #[test]
    fn the_preloads_lines_are_read_as_steps_and_counts() {
        let p = after(&["25000 shaders in the cache, file 812 of 2410 (33 %, 41 % of bytes), 173 s"]);
        assert_eq!((p.step, p.done, p.total), (1, 812, 2410));
        let known = "83559 pipelines known, 83559 to warm, named in 2.1 s (12 have no host pipeline here); 21000 made before by what is in them (marks, on RTX), 40 the same as another, 3 bad; 62500 to make, 10 processes";
        let p = after(&[known]);
        assert_eq!((p.step, p.done, p.total), (2, 0, 62500));
        let p = after(&[known, "3000 of 62500, 95 s"]);
        assert_eq!((p.step, p.done, p.total), (2, 3000, 62500));
        let p = after(&[known, "3000 of 62500, 95 s", "into the pipeline library: 5595 pipelines (loading and slow ones), 8 threads", "1000 of 5595 in the library, 12 s"]);
        assert_eq!((p.step, p.done, p.total), (3, 1000, 5595));
        // other lines change nothing
        let p = after(&[known, "pipeline 12 abc: the driver refused it", "every pipeline to make answered after 1 rounds"]);
        assert_eq!((p.step, p.done, p.total), (2, 0, 62500));
    }

    #[test]
    fn the_window_says_how_far_and_how_long() {
        assert_eq!(grouped(83559), "83,559");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000000), "1,000,000");
        let now = Instant::now();
        let p = Progress { step: 0, done: 0, total: 0, since: None };
        assert_eq!(lines(&p, now).0, "Getting started");
        let since = now.checked_sub(std::time::Duration::from_secs(600));
        let p = Progress { step: 2, done: 21000, total: 84000, since };
        let (step, count) = lines(&p, now);
        assert_eq!(step, "Step 2 of 3: Building pipelines");
        assert_eq!(count, "21,000 of 84,000 pipelines  (25 %)  about 30 min left");
        // too early to say
        let p = Progress { step: 2, done: 100, total: 84000, since: now.checked_sub(std::time::Duration::from_secs(2)) };
        assert_eq!(lines(&p, now).1, "100 of 84,000 pipelines  (0 %)");
    }
}

#[cfg(test)]
mod demo {
    use super::*;

    /// `OCHIN_PRELOAD_DEMO=<seconds>`: the window with a count that moves, to look at it.
    #[test]
    #[ignore = "opens a window; run with OCHIN_PRELOAD_DEMO"]
    fn the_window_for_a_look() {
        let Some(secs) = std::env::var("OCHIN_PRELOAD_DEMO").ok().and_then(|v| v.parse::<u64>().ok()) else { return };
        ENDED.store(false, Ordering::Relaxed);
        *PROGRESS.lock().unwrap() = Progress {
            step: 2,
            done: 21000,
            total: 83559,
            since: Instant::now().checked_sub(std::time::Duration::from_secs(640)),
        };
        std::thread::spawn(move || {
            for _ in 0..secs * 4 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                PROGRESS.lock().unwrap().done += 40;
            }
            ENDED.store(true, Ordering::Relaxed);
        });
        window::show();
    }
}
