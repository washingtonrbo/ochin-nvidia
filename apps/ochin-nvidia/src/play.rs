//! `darner play`, and `darner` started with no command at all (a double
//! click): the title with the settings this fork plays with, so that the
//! program alone, put beside the title's `game_scarlett_master.exe`, is all
//! there is to start. What `scripts\play-nvidia.ps1` does, built in.
//!
//! Nothing is written beside the program or into the title's folder: the
//! settings the F1 menu saves (`ochin-settings.txt`), the logs and NVIDIA's
//! files are kept under `%LOCALAPPDATA%\darner`, where the caches and the
//! saves already are.
//!
//! NVIDIA's DLSS and frame generation files are NVIDIA's and are not part of
//! this program. Where they are missing, the first start asks once whether to
//! fetch them from NVIDIA's own GitHub (`darner get-dlss` does it later);
//! without them the title runs with its own upscaling.
//!
//! AMD's FSR 3 frame generation files are AMD's, likewise: on a card without
//! DLSS Frame Generation (or with FSR 3 chosen in F1) the first start asks
//! once whether to fetch them from AMD's own GitHub (`darner get-fsr`).
//!
//! The one thing that goes beside the program: on a PC whose Direct3D 12 runs
//! no shader model 6.6 (Windows 10's own stops at 6.5), Microsoft's newer
//! runtime, `D3D12\D3D12Core.dll` from Microsoft's NuGet package, after asking
//! (`darner get-d3d12`). Windows loads it only from there (main.rs).
//!
//! MFG Unlocker, someone else's mod that unlocks DLSS Frame Generation on RTX
//! 20 and 30 cards, is an option (F1, MFG UNLOCKER; off by default, asked once
//! on such a card): on, it is fetched from its author's GitHub release into
//! `%LOCALAPPDATA%\darner\mfg-unlocker` and loaded by this program at a start
//! with DLSS frame generation on or ready (`darner get-mfg` fetches it by
//! hand). It writes its own logs and settings beside the program.

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The title's executable, looked for beside this program.
const GAME: &str = "game_scarlett_master.exe";

/// `scripts\get-nvidia-sdks.ps1`, run by Windows PowerShell.
const FETCH: &str = include_str!("../../../scripts/get-nvidia-sdks.ps1");

/// `scripts\get-amd-fsr.ps1`, run by Windows PowerShell.
const FETCH_FSR: &str = include_str!("../../../scripts/get-amd-fsr.ps1");

/// `scripts\get-d3d12.ps1`, run by Windows PowerShell.
const FETCH_D3D12: &str = include_str!("../../../scripts/get-d3d12.ps1");

/// The two AMD files FSR 3 frame generation loads.
const FSR_FILES: [&str; 2] = ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"];

/// The settings the title is started with (`scripts\play-nvidia.ps1` has
/// the same, with what each is for).
const SETTINGS: &[(&str, &str)] = &[
    // Submission and copy machinery
    ("OCHIN_THIN", "1"),
    ("OCHIN_JOIN_PARTS", "auto"),
    ("OCHIN_RELAY", "2"),
    ("OCHIN_RELAY_COPY", "1"),
    ("OCHIN_WIDE_BACK", "1"),
    ("OCHIN_CARD_REHASH_RUNS", "1"),
    ("OCHIN_JOIN_COPIES", "1"),
    ("OCHIN_CARD_STEPS", "2"),
    // Not OCHIN_CARD_AWAKE (a compute job kept running between the submissions): measured in
    // the game it was slower, 17.4 frames a second against 19.0 on an RTX 4070 Ti SUPER, and it
    // held a menu back (#771). `--set OCHIN_CARD_AWAKE=1` turns it on.
    ("OCHIN_CARD_BUFFERS_MIN_KB", "64"),
    ("OCHIN_INDIRECT_WINDOW", "1"),
    ("OCHIN_INDIRECT_BATCH", "2"),
    ("OCHIN_UPLOAD_AHEAD", "1"),
    ("OCHIN_SHOW_AFTER", "1"),
    // a slot written with another texture shows what it showed until the new one's upload has
    // run, not the neutral stand-in (discussion #4669, PR #4602); cam-city60: stand-in shown
    // 77,554 times a minute at the old default, 0 at 2, same fps
    ("OCHIN_KEEP_SHOWN", "2"),
    // Windows (views of title memory outside buffers) are held page by page: only 64 KiB pages
    // that hold something take memory, and the CPU writes them in place. Downtown fly-through,
    // RTX 5070, 2026-12-01: commit 29.4-29.6 GB against 33.3 GB, same fps and card time.
    // USER TEST BUILD 2026-12-01: the texture park on (no small copies).
    ("OCHIN_TEX_PARK", "1"),
    // While a slot waits for its texture it shows a tiny copy of that very texture, not the
    // gray stand-in and not another texture: leaves are drawn with the texture's alpha, and
    // either made trees blink or turn white for a frame (about 200,000 such slots in a
    // six-minute run, discussion #4986).
    // OFF again 2026-12-01: with it on by default the device was lost with "invalid call"
    // (0x887A0001) 3.6 s after the start, before the menu (the user's run, v2026.12.01.02).
    // ("OCHIN_NO_NEUTRAL", "2"),
    // Shared render targets (OCHIN_ALIAS_TARGETS=2, about 0.8 GB of the card) are off again:
    // in the 2026-12-01 test build ~25 testers saw streaked car paint and glass, colour fringes
    // and outlines, and uninitialised probe data in cutscenes. Mode 2 cannot show that a target
    // the title reads in a later frame still holds its texels (title reads of another target's
    // writes count as console_same, which the host leaves undefined; an activation discards the
    // whole texture where the console loses one page).
    // ("OCHIN_ALIAS_TARGETS", "2"),
    // Page buffers mode 3: the windows' CPU side only reserved and their shader side held page by
    // page, not one buffer each in the PC's memory shared with the card. Off in the 2026-12-01
    // test build while its rainbow textures were bisected, then on for 20 GB PCs only. City
    // flights, RTX 5070, 2026-12-02, four runs: 15.8-16.3 fps against 15.7-16.0, commit 2.7-2.9 GB
    // and shared-with-card 1.9-2.3 GB lower, flicker counts no higher, recordings clean. #94
    // (96 GB PC) had 12.2 GB of these buffers in shared memory.
    ("OCHIN_PAGE_BUFFERS", "3"),
    // Write-watch askings of one submission joined over the gap their measured cost gives, not a
    // fixed 512 KiB (only how ranges are grouped, not what is asked). City flights, RTX 5070,
    // 2026-12-02, three each: 15.89/16.45/15.80 fps against 15.56/16.04/15.77, the submitting
    // thread's asking 27.5 ms a frame against 30.1, flicker counts the same.
    ("OCHIN_ASK_JOIN_COST", "1"),
    // The card-side hashes of copies share one buffer instead of 64 KiB each (196 MB -> 4 MB).
    // USER TEST BUILD 2026-12-01: off while the rainbow-texture fault is bisected.
    // ("OCHIN_PACK_SMALL", "1"),
    // The card copies, the heaps' wait and the sending go to a second thread (mode 2 keeps the
    // submissions on the line's thread in the cases that could send one wrong frame): 5.5-7.5 ms
    // a frame off the busiest thread, 15.3-16.6 fps against 15.0 on the full route.
    // USER TEST BUILD 2026-12-01: off while the rainbow-texture fault is bisected.
    // ("OCHIN_SUBMIT_SPLIT", "2"),
    // USER TEST BUILD 2026-12-01: off while the rainbow-texture fault is bisected.
    // ("OCHIN_OFF_LINE", "1"),
    ("OCHIN_MAP_THREADS", "1"),
    ("OCHIN_PRESENT_RELEASE", "2"),
    // A frame's texture passes within 8 ms together; helpers woken at each submission's start
    // (foxhound 0.2.0-pre.4, from its PR #13; its launcher sets 8 and 1)
    ("OCHIN_TEXSPK_PASS_MS", "8"),
    ("OCHIN_PASSES_HOT", "1"),
    // The layer's threads a frame waits for, above normal priority (foxhound: cutscene worst second 74.8 -> 63.8 ms)
    ("OCHIN_HELPER_PRIORITY", "1"),
    // The title's "highest" job threads held at normal, below the submitting thread and those
    // helpers; time critical (audio) kept (Series S bench, RTX 5070 + Ryzen 5 7500X3D: frame time
    // in the heavy part 44.7 -> 40.8 ms, p99 55.6 -> 50.5 ms, textures shown in time far more often)
    ("OCHIN_TITLE_PRIORITY_MAX", "0"),
    // Shader writes into big write-combined copies stay on the card
    ("OCHIN_WC_NO_BACK", "1"),
    ("OCHIN_WC_NO_BACK_MIN_KB", "1024"),
    // The title's page-mapping copies kept without Windows views
    ("OCHIN_SOFT_VIEWS", "copies"),
    // Textures
    ("OCHIN_TEXTURE_POOL", "1"),
    ("OCHIN_RIPE_BLOCKS", "0"),
    ("OCHIN_TEXTURE_NO_WAIT", "1"),
    ("OCHIN_TEXTURE_CATCHUP", "1"),
    ("OCHIN_TEXTURE_STAGE_MS", "24"),
    // Off again (2026-11-28) while foliage flickers in play: was "auto".
    ("OCHIN_LEVELS_ON_DEMAND", "0"),
    // Off while foliage flickers in the combined build (#1006 with wave 1, 2026-11-28).
    ("OCHIN_PRELUDE_UPLOADS", "1"),
    ("OCHIN_SHOW_NEW_LATER", "1"),
    // Small textures at 4 KiB in the pool. One switch, RTX 2060, Series S:
    // about 10 fps to 13, about 800 MB less on the card (2026-11-28).
    // The device losses that kept this off are where the switch is read.
    // Off again (2026-11-28): with it on, trees flashed in and out in play.
    ("OCHIN_POOL_SMALL", "0"),
    ("OCHIN_TABLED_REREAD", "1"),
    ("OCHIN_QUEUE_HOST_TEXTURES", "0"),
    // Descriptor heaps' records
    ("OCHIN_HEAP_SYNC_FIRST", "1"),
    ("OCHIN_SYNC_IN_PLACE", "1"),
    ("OCHIN_SPANS_QUICK", "1"),
    ("OCHIN_SYNC_FINE", "1"),
    ("OCHIN_HEAP_SYNC_AT_SUBMIT", "1"),
    // Light without the title's ray tracing
    ("OCHIN_AMBIENT", "0.8"),
    ("OCHIN_AMBIENT_AIR", "1"),
    // (OCHIN_AMBIENT_SPECULAR off: its stand-in reflections took garbage colours, whole
    // vehicles green or purple, 2026-11-28; F1 REFLECTION ESTIMATE turns it on)
    // Rays miss every node while the structure builder is off (no garbage
    // light from unbuilt structures: purple/magenta plants)
    ("OCHIN_BVH_MISS", "1"),
    // NaN and infinity in written colours become 0 (no black blobs spread
    // by blur and the temporal upscaler)
    ("OCHIN_NAN_SCRUB", "1"),
    // Pixel programs keep the console's early depth test
    ("OCHIN_EARLY_DEPTH", "1"),
    // 默认跳过人脸重定位和热浪过程；启用人脸修复的启动器会只保留热浪跳过。
    // Left out: the face-relocation compute and the heat-haze pass
    ("OCHIN_LEAVE_OUT", "02384a60fda6f2d0,731a39171b568298"),
    // Pipelines the title makes are written down, for `darner warm`
    ("OCHIN_PIPELINE_BOOK", "1"),
    // Memory stack (skornuta): texture slots left unused are given back, old command allocators
    // are taken anew, small buffers share card memory (off since .8; on again 2026-11-28)
    ("OCHIN_SLOT_EVICT", "1"),
    // Off (2026-11-30): the marks are a read of their buffer, a branch and an atomic write
    // at every texture a shader picks from the heap, in 839 of a frame's 1231 shaders. On an
    // RTX 3090 at native 1440p a recorded frame took 62.8 ms on the card with them and 52.1
    // without (the same picture), and the opening's two steady stretches 47.6 -> 40.4 and
    // 42.3 -> 37.0 ms a frame (one run each). Without them every slot picked by index
    // counts as sampled lately (the order of uploads, first uploads over the room line);
    // slot eviction by them was off already. `OCHIN_SAMPLED_MARKS=1` has them again.
    ("OCHIN_SAMPLED_MARKS", "0"),
    // Off (2026-11-28): textures it let go flickered on foliage in play.
    ("OCHIN_SAMPLED_EVICT", "0"),
    ("OCHIN_ALLOCATOR_TRIM", "1"),
    ("OCHIN_BUDGET_PACK", "1"),
    // The set the 2026-11-30 native 1440p route benches ran with (route2,
    // DLAA, every run recorded and checked frame by frame): 15.7 fps without
    // it, 17.4-18.4 with it (stack9), dips 12.7-15.7 instead of 8.8-10.
    ("OCHIN_CARD_ALL", "1"),
    // Not OCHIN_UAV_FOLD=1 (it was in v2026.11.30.03): with it a host list
    // fails to close (0x80070057, issue 4081) within minutes of play, three
    // times in 11 minutes on an RTX 5080, and never in 47 minutes without it.
    // Its own share of the gain above was not measured apart from the rest.
    ("OCHIN_WAIT_SHARE", "1"),
    ("OCHIN_QUIET_WAITS", "1"),
    // Not OCHIN_COMPILE_MEMORY=0 (it was in v2026.11.30.01): without the
    // memory admission the warm-up's 8 processes compile at once on 16 GB PCs
    // (issue 4017 suspect); its gain here was within noise (16.2 vs 15.7 fps).
    ("OCHIN_TEXTURE_SOFT_MB", "3000"),
    ("OCHIN_LAZY_COMPARE_MB", "64"),
    ("OCHIN_LAZY_NARROW", "1"),
    ("OCHIN_TABLE_SAME", "1"),
    ("OCHIN_CARD_CPU_FILE", "1"),
    // Not the #3838 copy-back classes (OCHIN_UNIFIED_BACK with WC_PIECES=2,
    // WC_NO_BACK_PC=1, WC_NO_BACK_MIN_BYTES=1024; on in v2026.11.30.01): shader
    // writes left on the card in write-combined memory pulled faces and hair
    // to a point on every card, Series S and X, RT on and off (#4028 #4055
    // #4012 #4024 #4038 #4058; none on .29.05), the fault the UNIFIED_ALIAS
    // note in shadow.rs describes. Their gain was 1 fps.
    // A contributor's performance settings (CREDITS.md, the "scarlett" branch): the graphics-heap
    // twin, 256-byte constant buffers at level 1, the watched write sites and shared texture copies.
    // Native 1440p DLAA city flights, RTX 5070, 2026-12-02: 16.3 fps against 14.1 (+15 %), the
    // same flicker counts, no deaths in 8 runs. Level 2 of CBV_ALIGN stays off (two deaths: the
    // title's material heap ran out).
    ("OCHIN_HEAP_TWIN", "1"),
    ("OCHIN_CBV_ALIGN", "1"),
    ("OCHIN_WRITE_SITES", "auto"),
    ("OCHIN_ALIAS_SHARE", "1"),
    // The rest of the Scarlett tree's defaults, the build the player played (2026-12-02): split
    // sending (mode 1), the present queue, the title's threads left to Windows' scheduler (its
    // `fast` mapping measured 4.7 ms a frame slower on an i9-13900K), and GPU writes into
    // non-coherent graphics memory not copied back. Flights 2026-12-02 (city route, two each):
    // 15.39/15.32 fps against 13.40/14.66 without them, flicker 11/29 against 23/27, no deaths.
    // A player's report (Codeberg, 2026-12-02): SUBMIT_SPLIT=1 alone took submit-thread prep from
    // 43.4 to 27.3 ms over 32 minutes in the world, frames over 50 ms from 8.5/s to 2.2/s.
    // Split sending and the present queue are off again (user's play of the 79548f7e test build,
    // 2026-12-02): with them, distant trees flickered out now and then; `--set
    // OCHIN_SUBMIT_SPLIT=0 --set OCHIN_PRESENT_QUEUE=0` took that away, NONCOHERENT_NO_BACK=0 did
    // not. `--set OCHIN_SUBMIT_SPLIT=1` (and PRESENT_QUEUE=1) has them for measuring.
    ("OCHIN_TITLE_AFFINITY", "free"),
    ("OCHIN_NONCOHERENT_NO_BACK", "1"),
    // The wave-wide programs the skip list leaves out (the temporal resolves and the SSR
    // pre-pass: 71883e40620a567a, 7168dd781ca7efb9, 34992f2b65a789a5) folded exactly with an LDS
    // barrier, so they translate instead of being dropped: their absence left reflections
    // smeared and ghosting (#74, #41). City flights 2026-12-02: 15.22/14.31 fps against 15.29, no
    // deaths, recordings clean (no garbage on glass or cars). Part of the shader cache key.
    // The SSR pre-pass (34992f2b65a789a5) is left out: folded, it washed out the phone's screen and
    // glass (#267, the reporter's per-hash runs: the two resolves alone look right, it alone does
    // not). `--set OCHIN_EXACT64=1` folds all three again.
    ("OCHIN_EXACT64", "71883e40620a567a+7168dd781ca7efb9"),
];

/// Settings a start keeps from its surroundings; every other
/// `OCHIN_...` variable is cleared before the settings are put in (a
/// restart from the menu inherits the last run's).
///
/// `OCHIN_HOME` and `OCHIN_ADAPTER` are read again after the clearing:
/// the cache and save folders (`Config::load` in `run`), the restart the F1
/// menu or the warm-up starts (which inherits this environment), and the
/// card the host device is made on. Cleared, the caches and saves went to
/// `%LOCALAPPDATA%` with `OCHIN_HOME` set (#472), and a named card was
/// passed over for the one with the most memory.
/// PCs with at most this much RAM are small for tmpfs mirrors ([`linux_tmpfs_mirrors`]).
const LOW_RAM_GB: u64 = 20;

/// The PC's physical memory in GB (rounded up: a "16 GB" PC reports a little less).
#[cfg(windows)]
fn pc_ram_gb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure of ours.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then(|| status.ullTotalPhys.div_ceil(1 << 30))
}

#[cfg(not(windows))]
fn pc_ram_gb() -> Option<u64> {
    None
}

/// Linux (Proton/Wine): the CPU mirrors (`OCHIN_CARD_CPU_FILE`) go to tmpfs, `/dev/shm`, when
/// the PC has more than [`LOW_RAM_GB`] of RAM and tmpfs has [`TMPFS_ROOM_GB`] free. Codeberg #144
/// (RTX 5070 Ti, 32 GB, btrfs with zstd): ~3,800 mapped-shared mirror files on btrfs put 28-31% of
/// the game's CPU in the kernel (btrfs_page_mkwrite spin locks, TLB-flush interrupts); on
/// /dev/shm 12-15%, prep median/p90 32/105 -> 20/31 ms, fps p10 9.8 -> 21.7. Pages of a shared
/// file mapping take RAM on either; tmpfs only never writes them to a disk, so small-RAM PCs keep
/// the cache folder. `OCHIN_MIRRORS_TMPFS=0` keeps it too.
#[cfg(windows)]
pub(crate) fn linux_tmpfs_mirrors() -> Option<std::path::PathBuf> {
    if std::env::var("OCHIN_MIRRORS_TMPFS").as_deref() == Ok("0") || !crate::on_wine() {
        return None;
    }
    // Wine maps the Linux root to Z:.
    let shm = std::path::Path::new(r"Z:\dev\shm");
    let room_gb = free_gb(shm)?;
    if !pc_ram_gb().is_some_and(|gb| gb > LOW_RAM_GB) || room_gb < TMPFS_ROOM_GB {
        return None;
    }
    let folder = shm.join("darner-cpu-mirrors");
    std::fs::create_dir_all(&folder).ok()?;
    // Files of a run that crashed stay in RAM until removed; the previous process is gone
    // (`lifecycle::wait_for_previous` ran before this).
    for entry in std::fs::read_dir(&folder).ok()?.flatten() {
        let _ = std::fs::remove_file(entry.path());
    }
    println!("cpu mirrors    on tmpfs (/dev/shm, {room_gb} GB free): no disk file system locks (OCHIN_MIRRORS_TMPFS=0 for the cache folder)");
    Some(folder)
}

#[cfg(not(windows))]
pub(crate) fn linux_tmpfs_mirrors() -> Option<std::path::PathBuf> {
    None
}

/// Free space tmpfs needs for the mirrors: Series S flights used ~3.3 GB of them (#144).
const TMPFS_ROOM_GB: u64 = 8;

#[cfg(windows)]
fn free_gb(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    if !path.is_dir() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and one out value of ours; the others may be null.
    (unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free >> 30)
}

const KEPT: &[&str] = &[
    "OCHIN_HOME",
    "OCHIN_ADAPTER",
    "OCHIN_CONFIG",
    "OCHIN_GAME_DIR",
    "OCHIN_CACHE_DIR",
    "OCHIN_DATA_DIR",
    "OCHIN_STREAMLINE_DIR",
    "OCHIN_FIDELITYFX_DIR",
    "OCHIN_LOG",
    "OCHIN_ALLOW_MODDED",
    "OCHIN_MENU_PAD",
    "OCHIN_NATIVE_MOUSE",
    "OCHIN_MOUSE_SENS",
    "OCHIN_MOUSE_INVERT_Y",
    "OCHIN_WHEEL_SENS",
    "OCHIN_WHEEL_SCROLL_INVERT",
    "OCHIN_MAP_DRAG_SENS",
    "OCHIN_MAP_DRAG_INVERT",
    "OCHIN_MENU_MOUSE",
    "OCHIN_VEHICLE_AUTO_CENTER",
    "OCHIN_PROMPTS",
];

/// A `OCHIN_...` variable (in any case, as Windows reads the names) that is not a kept path.
fn stale_switch(name: &str) -> bool {
    name.get(.."OCHIN_".len()).is_some_and(|p| p.eq_ignore_ascii_case("OCHIN_")) && !KEPT.iter().any(|kept| name.eq_ignore_ascii_case(kept))
}

const FG_TYPES: [&str; 4] = ["auto", "dlss", "fsr", "fsr4"];
/// Not a switch: what `settings` turned off for want of DLSS, for `prepare` to say and take out.
const NO_DLSS_NOTE: &str = "OCHIN_MENU_NO_DLSS_NOTE";
/// The default mouse and keyboard bindings, written beside the settings on first use.
const MNK_BINDINGS: &str = include_str!("../../../bindings.ini");

/// Writes the default bindings to `file` if nothing is there, and never over a file that is:
/// the file is made and opened in one step that fails when it exists (`create_new`), and
/// that is taken as done. It was "not a file? then write", two steps: a `bindings.ini` the
/// first could not see (a file the system would not answer for just then, or one made in
/// between by a second start or by the player) was emptied and written over by the second,
/// and the keys the player had set were gone.
fn default_bindings(file: &Path) -> std::io::Result<()> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
        Ok(mut new) => new.write_all(MNK_BINDINGS.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

const RESOLUTIONS: [&str; 3] = ["1440", "1080to1440", "4k"];
const DLSS_MODES: [&str; 6] = ["off", "dlaa", "quality", "balanced", "performance", "ultraperformance"];
/// The Series S scene heights the F1 menu offers and the DLSS mode of each: the picture
/// is 1920x1080, the scene that mode's share of it (720: the game's own size, and what
/// it stays at without DLSS: the title's own FidelityFX path from 540 stopped it at the
/// start, 0xc0000094, a division by zero in the title, 2026-11-28).
/// 360 (ultra performance) is also the one size DLSS takes where a driver-side DLSS override
/// at ultra performance answers 640x360 for every mode (an RTX 3060, 2026-11-28).
/// No 1080: with its scene at DLAA's 1920x1080 the Series S title stops during the boot
/// screens (`Mode::on_console`, #707, #710), so DLAA asked on Series S (the DLSS line,
/// `--dlss dlaa`, a 1080 saved before) is 720's quality.
const S_SIZES: [(&str, &str); 4] = [("720", "quality"), ("626", "balanced"), ("540", "performance"), ("360", "ultraperformance")];

#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Play {
    /// The title's executable. Without it: `game_scarlett_master.exe` beside
    /// this program, else in the current folder.
    exe: Option<PathBuf>,
    /// The Series S profile (1280x720 inside: faster, softer).
    #[arg(long)]
    series_s: bool,
    /// 1440: output and scene 2560x1440; 1080to1440: scene 1920x1080
    /// upscaled by the title; 4k: the stock 3840x2160 output.
    #[arg(long, default_value = "1440", value_parser = RESOLUTIONS)]
    res: String,
    /// DLSS in place of the title's upscaling (needs NVIDIA's files); dlaa is
    /// quality on Series S, whose game stops at DLAA's scene size.
    #[arg(long, default_value = "quality", value_parser = DLSS_MODES)]
    dlss: String,
    /// DLSS frame generation on from the start: frames shown for each one
    /// rendered, 2 to 6. Without it, it is off (see `--framegen-ready`).
    #[arg(long, value_parser = clap::value_parser!(u32).range(2..=6))]
    framegen: Option<u32>,
    /// Frame generation made ready but off at the start, so that the F1 menu
    /// switches it while playing. Not by default: ready but off, frames go
    /// through Streamline's swap chain, which held an RTX 5070 Ti's first
    /// playable part at 14 a second (20 without).
    #[arg(long)]
    framegen_ready: bool,
    /// (The default now; still taken.)
    #[arg(long)]
    no_framegen_ready: bool,
    /// Which frame generation: auto (DLSS frame generation where the card has
    /// it, RTX 40 and later, else AMD FSR 3), dlss, fsr, or experimental fsr4 (2X at most).
    /// FSR 4 can use the SDK's PC FidelityFX upscaler. FSR 3
    /// needs AMD's FidelityFX DLLs (`OCHIN_FIDELITYFX_DIR`, else a
    /// `fidelityfx` folder beside this program) and DLSS on, on either console.
    #[arg(long, default_value = "auto", value_parser = FG_TYPES)]
    fg_type: String,
    /// Frames a second at most (30: the title's own rate; 1000: no cap).
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=1000))]
    fps: u32,
    /// Add or override a switch, as often as needed: `--set OCHIN_X=1`.
    #[arg(long = "set", value_name = "NAME=VALUE")]
    more: Vec<String>,
    /// Make every shader before the title starts (`darner preload`, as the
    /// F1 menu's "PRELOAD SHADERS" does): a while, maybe long.
    #[arg(long)]
    pub(crate) preload: bool,
}

/// What a preload is, said before it begins.
/// Play mode's default switches, `NAME=VALUE` a line ([`SETTINGS`]): `darner play-defaults`, read
/// by `scripts\play-nvidia.ps1` so that its starts and `darner play`'s cannot drift apart (#205).
pub(crate) fn print_defaults() {
    for (name, value) in SETTINGS {
        println!("{name}={value}");
    }
}

pub(crate) fn explain_preload() {
    println!();
    println!("Preloading shaders: every shader of the title is translated, then the pipelines the game");
    println!("made in earlier runs are built, and those it needs while loading are stored where it loads");
    println!("them from at the start, so it does not stop to make them while you play.");
    println!("This takes a while, and possibly a long time, depending on your hardware (CPU above all).");
    println!("What is done is kept: stopped (close this window), the next preload goes on from there.");
    println!("A later update of this build, or a new graphics driver, may need a new preload.");
    println!();
}

/// The cache's folders `clear_shaders` deletes: the translated shaders, and the
/// pipelines made of them with what was written down of them (the pipeline
/// book, the library, the warm-up's progress). The translated title (`images`)
/// is left: it is not made of shaders, and making it again takes a while.
const SHADER_FOLDERS: [&str; 2] = ["shaders", "pipelines"];

/// The F1 menu's "CLEAR SHADER CACHE" (`OCHIN_CLEAR_SHADERS=1` at the start
/// it asks for, #496) and `darner clear-shaders`: deletes what the title's
/// shaders were made into so far, so the next start makes them again (as the
/// game goes, or all at once with a preload). Settings, saves and logs are not
/// in the cache and stay; the graphics driver's own copies are in its shader
/// cache, which Windows' Disk Cleanup (DirectX Shader Cache) clears.
pub(crate) fn clear_shaders() -> Result<()> {
    let cfg = ochin_core::Config::load()?;
    println!("Clearing the shader cache in {} ...", cfg.cache_dir.display());
    let freed = clear_shaders_in(&cfg.cache_dir)
        .with_context(|| format!("clearing the shader cache in {} (is the game still running?)", cfg.cache_dir.display()))?;
    println!("Shader cache cleared: {:.0} MB freed. Shaders are made again as you play, or all at once with a preload.", freed as f64 / 1e6);
    Ok(())
}

/// The file in the cache that names the translator its shaders were made with.
const TRANSLATOR_MARK: &str = "translator.txt";

/// At a start: a cache whose shaders were made by another translator (an
/// update that changed how shaders are translated, or a cache from before
/// this check) holds nothing this build reads, only disk space; its translated
/// shaders (`shaders/`) and compiled host pipeline artifacts inside `pipelines/`
/// are deleted, while the title's translator-independent pipeline book
/// (`known-pipelines.bin`, `known-shaders.bin`, `early-pipelines.txt`,
/// `slow-pipelines.txt`, `static-samplers.txt`) stays so `preload` can rebuild
/// host pipelines for the new translator. The mark then names this build's
/// translator. A cache from a build with the same translator is kept. Not done
/// for a cache folder the caller named (`OCHIN_CACHE_DIR`: benches and A/B
/// runs share one between builds), nor with `OCHIN_KEEP_OLD_SHADERS=1`.
pub(crate) fn clear_stale_shaders(named_cache: bool) {
    if named_cache || std::env::var_os("OCHIN_KEEP_OLD_SHADERS").is_some_and(|v| v == "1") {
        return;
    }
    let Some(id) = ochin_hle::modules::d3d12x::shader_translator_id() else { return };
    let Ok(cfg) = ochin_core::Config::load() else { return };
    match clear_stale_in(&cfg.cache_dir, &id) {
        Ok(Some(freed)) => println!(
            "This update translates shaders differently: the old shader cache ({:.0} MB) was deleted; shaders are made again.",
            freed as f64 / 1e6
        ),
        Ok(None) => {}
        Err(e) => println!("The old shader cache was not deleted: {e}. Starting the game."),
    }
}

/// `Some(bytes freed)` when `cache` held translated shaders or host pipeline
/// artifacts of another translator than `id` (or had no mark) and they were
/// deleted; the mark then names `id`.
fn clear_stale_in(cache: &Path, id: &str) -> std::io::Result<Option<u64>> {
    let mark = cache.join(TRANSLATOR_MARK);
    let old = std::fs::read_to_string(&mark).ok();
    if old.as_deref().map(str::trim) == Some(id) {
        return Ok(None);
    }
    let freed = clear_stale_artifacts_in(cache)?;
    std::fs::create_dir_all(cache)?;
    std::fs::write(&mark, id)?;
    Ok(freed)
}

/// Whether a direct entry in `cache/pipelines` is a translator-dependent host
/// build artifact rather than part of the title's recorded pipeline book.
fn is_stale_pipeline_entry(name: &str) -> bool {
    name == "adapters"
        || name == "warm-done.txt"
        || name == "warm-bad.txt"
        || name.starts_with("host-pipelines.")
}

/// Deletes translated shaders (`shaders/`) and compiled host pipeline
/// artifacts in `pipelines/`, keeping the title's translator-independent
/// pipeline book (`known-*.bin`, `early-pipelines.txt`, `slow-pipelines.txt`,
/// `static-samplers.txt`). Returns `Some(bytes freed)` if any stale entry was
/// present and removed.
fn clear_stale_artifacts_in(cache: &Path) -> std::io::Result<Option<u64>> {
    let mut removed = false;
    let mut freed = 0u64;
    let shaders = cache.join("shaders");
    if shaders.is_dir() {
        freed += dir_size(&shaders);
        std::fs::remove_dir_all(&shaders)?;
        removed = true;
    }
    let pipelines = cache.join("pipelines");
    if pipelines.is_dir() {
        for entry in std::fs::read_dir(&pipelines)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !is_stale_pipeline_entry(name) {
                continue;
            }
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                freed += dir_size(&path);
                std::fs::remove_dir_all(&path)?;
            } else {
                freed += entry.metadata().map_or(0, |m| m.len());
                std::fs::remove_file(&path)?;
            }
            removed = true;
        }
    }
    Ok(removed.then_some(freed))
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Deletes `SHADER_FOLDERS` in `cache` and returns how many bytes their files
/// held. A folder that is not there is not an error.
fn clear_shaders_in(cache: &Path) -> std::io::Result<u64> {
    let mut freed = 0;
    for folder in SHADER_FOLDERS {
        let dir = cache.join(folder);
        if !dir.is_dir() {
            continue;
        }
        let held = dir_size(&dir);
        std::fs::remove_dir_all(&dir)?;
        freed += held;
    }
    Ok(freed)
}

/// Runs `darner preload` over the title's folder with this start's settings
/// (the translations depend on them), then lets the start go on, whatever came of it.
pub(crate) fn preload(exe: &Path, warmup_mark: Option<&Path>) {
    let folder = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let began = std::time::Instant::now();
    // In a window of its own (`preload_ui`): how far it is, and a button to play now.
    let done = match std::env::current_exe().map(|program| crate::preload_ui::run(&program, &folder)) {
        Ok(crate::preload_ui::Outcome::Finished(done)) => done,
        Ok(crate::preload_ui::Outcome::PlayNow) => {
            println!(
                "The preload was stopped to play after {:.1} min; what it made is kept, and the next preload goes on from there. Starting the game.",
                began.elapsed().as_secs_f64() / 60.0
            );
            return;
        }
        Ok(crate::preload_ui::Outcome::Quit) => {
            println!("The preload was stopped; what it made is kept. Not starting the game.");
            std::process::exit(0);
        }
        Err(e) => Err(e),
    };
    finish_preload(done, warmup_mark, began.elapsed().as_secs_f64() / 60.0);
}

fn finish_preload(done: std::io::Result<std::process::ExitStatus>, warmup_mark: Option<&Path>, minutes: f64) {
    match done {
        Ok(s) if s.success() => {
            if let Some(mark) = warmup_mark {
                // The marker records a completed preload. Its presence alone matters.
                let written = mark.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
                    std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(mark)
                });
                if let Err(e) = written {
                    println!("Could not record the completed preload ({}): {e}", mark.display());
                }
            }
            println!("Shaders preloaded in {minutes:.1} min. Starting the game.");
        }
        Ok(s) => println!("The preload stopped ({s}) after {minutes:.1} min; what it did is kept. Starting the game."),
        Err(e) => println!("The preload did not start ({e}). Starting the game."),
    }
}

/// `path` without the verbatim prefix `fs::canonicalize` gives it on Windows:
/// `\\?\C:\x` becomes `C:\x`, and a network share's `\\?\UNC\server\share\x`
/// (or a mapped drive's) becomes `\\server\share\x`.
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)),
    }
}

/// `%LOCALAPPDATA%\darner`, or the folder `OCHIN_HOME` names.
fn home() -> Result<PathBuf> {
    if let Some(home) = ochin_core::config::home_override() {
        return Ok(home);
    }
    let base = std::env::var_os("LOCALAPPDATA").context("no %LOCALAPPDATA% to keep settings and logs in")?;
    Ok(PathBuf::from(base).join("ochin-nvidia"))
}

/// `darner pads`: the pad settings `ochin-settings.txt` holds (`OCHIN_PAD_BUTTONS`,
/// `OCHIN_GENERIC_PADS`, `OCHIN_DUALSENSE`) put into the environment, as a start puts them,
/// so it shows what the game will read. One already in the environment is kept.
pub fn pad_settings() {
    let Ok(home) = home() else { return };
    let text = std::fs::read_to_string(home.join("ochin-settings.txt")).unwrap_or_default();
    // The last line of a setting wins, as at a start.
    for (k, v) in parse_menu(&text).into_iter().rev() {
        let pads = k.starts_with("OCHIN_PAD_") || k == "OCHIN_GENERIC_PADS" || k == "OCHIN_DUALSENSE";
        if pads && std::env::var_os(&k).is_none() {
            // SAFETY: called before any other thread is started.
            unsafe { std::env::set_var(k, v) };
        }
    }
}

/// Where `darner get-dlss` puts NVIDIA's files.
fn nvidia_home() -> Result<PathBuf> {
    Ok(home()?.join("nvidia-sdk"))
}

fn has_streamline(dir: &Path) -> bool {
    dir.join("sl.interposer.dll").is_file()
}

/// The folder with NVIDIA's files: the one `OCHIN_STREAMLINE_DIR` names,
/// where `get-dlss` puts them, or beside this program (a repository's
/// `nvidia-sdk`, or the files themselves).
fn streamline_dir(here: &Path) -> Option<PathBuf> {
    let named = std::env::var_os("OCHIN_STREAMLINE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let ours = nvidia_home().ok().map(|d| d.join("Streamline").join("bin").join("x64"));
    let beside = [here.join("nvidia-sdk").join("Streamline").join("bin").join("x64"), here.to_path_buf()];
    named.into_iter().chain(ours).chain(beside).find(|d| has_streamline(d))
}

/// Where `darner get-fsr` puts AMD's files.
fn amd_home() -> Result<PathBuf> {
    Ok(home()?.join("amd-fidelityfx"))
}

fn has_fsr(dir: &Path) -> bool {
    FSR_FILES.iter().all(|f| dir.join(f).is_file())
}

/// The folder with AMD's FSR 3 files: the one `OCHIN_FIDELITYFX_DIR` names,
/// where `get-fsr` puts them, or beside this program (a `fidelityfx` folder,
/// a repository's `amd-sdk`, or the files themselves).
fn fidelityfx_dir(here: &Path) -> Option<PathBuf> {
    let named = std::env::var_os("OCHIN_FIDELITYFX_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let ours = amd_home().ok();
    let beside = [here.join("fidelityfx"), here.join("amd-sdk").join("FidelityFX").join("bin"), here.to_path_buf()];
    named.into_iter().chain(ours).chain(beside).find(|d| has_fsr(d))
}

/// F1's ULTRA PERFORMANCE row: on, a start takes the cheapest picture and passes
/// whatever the other rows say, so that weak PCs can play at all (it looks a lot worse).
const ULTRA: &str = "OCHIN_MENU_ULTRA";
/// F1's PRESETS row (the menu sets the rows of each); `ultra` is ULTRA PERFORMANCE, which
/// also overrides here. Not saved, an older file's `OCHIN_MENU_ULTRA=1` is that preset.
const PRESET: &str = "OCHIN_MENU_PRESET";
const PRESETS: [&str; 7] = ["custom", "ultra", "low", "medium", "high", "veryhigh", "max"];
/// F1's RAY TRACING row: `off`, `software` (`OCHIN_BVH_BUILDER=1`) or `hardware`
/// (`OCHIN_HW_RT=1`; the two never run together, crate `ochin-gpu`, hwrt.rs). Not saved,
/// those two lines of an older file stand.
const RT: &str = "OCHIN_MENU_RT";
/// What ULTRA PERFORMANCE turns off: ray tracing (both kinds), the water light, the light,
/// reflection and fog estimates, repainted textures, the gray shadow lift.
const ULTRA_OFF: &[&str] = &[
    "OCHIN_BVH_BUILDER",
    "OCHIN_HW_RT",
    "OCHIN_WATER_LIGHT",
    "OCHIN_AMBIENT",
    "OCHIN_AMBIENT_SPECULAR",
    "OCHIN_AMBIENT_AIR",
    "OCHIN_PAINTED_EVERY",
    "OCHIN_SHADOW_LIFT",
];
/// ... the card memory it keeps under (6 GB in all, at most 1.5 GB of it for the title's
/// memory arenas, which go to the PC's memory past that) ...
const ULTRA_MEMORY: &[(&str, &str)] = &[("OCHIN_VRAM_BUDGET_MB", "6144"), ("OCHIN_MEMORY_CARD_MB", "1536")];
/// ... and the passes it leaves out: face relocation and heat haze (as the default does).
const ULTRA_LEAVE_OUT: &str = "02384a60fda6f2d0,731a39171b568298";

/// The saved choices a safe start leaves out ([`safe_start`]).
const SAFE_START_LEAVES_OUT: &[&str] = &[
    "OCHIN_MENU_RES",
    "OCHIN_MENU_RT",
    "OCHIN_MENU_PRESET",
    "OCHIN_MENU_ULTRA",
    "OCHIN_MENU_FRAMEGEN",
    "OCHIN_HW_RT",
    "OCHIN_BVH_BUILDER",
    "OCHIN_PAINTED_EVERY",
    "OCHIN_VRAM_BUDGET_MB",
    "OCHIN_TEXTURE_QUALITY",
    "OCHIN_FULLSCREEN",
];

/// Whether a Shift key is held as the program starts.
fn safe_start() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
        // SAFETY: reads the key's state; no pointers.
        (unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) } as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The version of the settings file this build writes (`SETTINGS_VERSION_KEY`).
const SETTINGS_VERSION: u32 = 2;
/// A `OCHIN_MENU_` name: kept in the file by the menu, never a switch of the run.
const SETTINGS_VERSION_KEY: &str = "OCHIN_MENU_SETTINGS_VERSION";
/// The player's own choices, which the one-time question never offers to remove: the
/// picture (resolution, DLSS, ray tracing, frame generation, preset, texture quality, the
/// video memory limit), the look (ambient light rows), controls and the stats panel. Every
/// other `OCHIN_...` line in the file is an engine switch: set by hand from the list of
/// switches, saved by an older menu's advanced rows, or left by an older build. Those are
/// what the question offers to remove, so the build's own defaults (the ones tested) apply.
fn players_own(key: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "OCHIN_MENU_",
        "OCHIN_PANEL",
        "OCHIN_MNK",
        "OCHIN_MOUSE_",
        "OCHIN_WHEEL_",
        "OCHIN_MAP_DRAG_",
        "OCHIN_PAD_",
    ];
    const NAMES: &[&str] = &[
        "OCHIN_ADAPTER",
        "OCHIN_ADVISOR",
        "OCHIN_FPS_LINE",
        "OCHIN_HUD_SIDE",
        "OCHIN_FULLSCREEN",
        "OCHIN_CONTROLS",
        "OCHIN_NATIVE_MOUSE",
        "OCHIN_VEHICLE_AUTO_CENTER",
        "OCHIN_IME_ENGLISH",
        "OCHIN_PROMPTS",
        "OCHIN_GENERIC_PADS",
        "OCHIN_DUALSENSE",
        "OCHIN_DLSS_PRESET",
        "OCHIN_MOVIE_GATE",
        "OCHIN_MFG_UNLOCKER",
        "OCHIN_FORCE_MFG_RTX40",
        "OCHIN_TEXTURE_QUALITY",
        "OCHIN_VRAM_BUDGET_MB",
        "OCHIN_AMBIENT",
        "OCHIN_AMBIENT_SPECULAR",
        "OCHIN_AMBIENT_AIR",
        "OCHIN_WATER_LIGHT",
        "OCHIN_SHADOW_LIFT",
        "OCHIN_PROBE_NEUTRAL",
        // (Saved by F1 rows too: the v2 question took them away, codeberg #80.)
        "OCHIN_TEARING",
        "OCHIN_SHARPEN",
        "OCHIN_SHARPENER",
        "OCHIN_KEY_STICK_MENU",
        "OCHIN_SHOW_CONSOLE",
    ];
    PREFIXES.iter().any(|p| key.starts_with(p)) || NAMES.contains(&key)
}

/// What a settings file of `text` becomes for this build, and the lines taken
/// out: `None` when it is of this version already (or newer). Every other
/// line stays as it is, in its place; the version line goes last.
fn migrated(text: &str) -> Option<(String, Vec<String>)> {
    let key_of = |l: &str| l.split_once('=').map(|(k, _)| k.trim().to_owned());
    let version = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.trim() == SETTINGS_VERSION_KEY)
        .filter_map(|(_, v)| v.trim().parse::<u32>().ok())
        .next_back()
        .unwrap_or(0);
    if version >= SETTINGS_VERSION {
        return None;
    }
    let (mut kept, mut gone) = (String::new(), Vec::new());
    for line in text.lines() {
        match key_of(line) {
            Some(k) if k == SETTINGS_VERSION_KEY => {}
            Some(k) if k.starts_with("OCHIN_") && !players_own(&k) => gone.push(line.trim().to_owned()),
            _ => {
                kept.push_str(line);
                kept.push_str("\r\n");
            }
        }
    }
    kept.push_str(&format!("{SETTINGS_VERSION_KEY}={SETTINGS_VERSION}\r\n"));
    Some((kept, gone))
}

/// Brings the settings file up to this build's version, once: the switches of
/// file that are not the player's own choices ([`players_own`]) are taken out, if the
/// player says yes ([`ask_reset`]), so the build's defaults apply, the file as it was kept beside it
/// (`ochin-settings.txt.before-v1`). What to tell the player. A file that
/// cannot be read or written is left alone.
fn migrate_settings(file: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    let Some((new, gone)) = migrated(&text) else { return Vec::new() };
    // The player decides: asked once, with the lines named. "No" keeps every
    // line and only notes the version, so the question does not come again.
    if !gone.is_empty() && !ask_reset(&gone) {
        let mut same = text.clone();
        if !same.is_empty() && !same.ends_with('\n') {
            same.push_str("\r\n");
        }
        same.push_str(&format!("{SETTINGS_VERSION_KEY}={SETTINGS_VERSION}\r\n"));
        let _ = std::fs::write(file, same);
        return vec!["Settings kept as they are (the recommended defaults of this version were declined).".to_owned()];
    }
    if !gone.is_empty() {
        let backup = file.with_file_name(format!("ochin-settings.txt.before-v{SETTINGS_VERSION}"));
        if !backup.exists() && std::fs::write(&backup, &text).is_err() {
            return Vec::new();
        }
    }
    if std::fs::write(file, new).is_err() {
        return Vec::new();
    }
    if gone.is_empty() {
        return Vec::new();
    }
    let mut said = vec![format!(
        "Settings updated for this version: {} engine switch line(s) were removed so the tested defaults apply (your file as it was: ochin-settings.txt.before-v{SETTINGS_VERSION}):",
        gone.len()
    )];
    said.extend(gone.iter().map(|l| format!("  {l}")));
    said
}

/// Asks the player whether the lines of `gone` may be taken out of the
/// settings file for this version's recommended defaults: a Yes/No box (a
/// start by double click or from a launcher has no console to answer in).
/// No box could be shown: no.
fn ask_reset(gone: &[String]) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO, MessageBoxW};
        let mut text = String::from(
            "This version of Darner changes how textures and video memory are handled, and its built-in engine settings are the ones tested to work best with it.\n\nYour settings file has engine switches from an earlier version, or set by hand, that would override them:\n\n",
        );
        for line in gone.iter().take(24) {
            text.push_str("    ");
            text.push_str(line);
            text.push('\n');
        }
        if gone.len() > 24 {
            text.push_str(&format!("    ... and {} more\n", gone.len() - 24));
        }
        text.push_str(
            "\nRecommended: remove these lines so the tested defaults apply. Your picture, texture quality, video memory limit, frame generation, controls and stats panel choices are kept, and your file as it was is saved as ochin-settings.txt.before-v2.\n\nYes: use the recommended settings.\nNo: keep my lines as they are.\n\nYou are asked this once.",
        );
        let wide = |t: &str| t.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (text, caption) = (wide(&text), wide("Ochin-NVIDIA: recommended settings"));
        // SAFETY: both strings are NUL-terminated and live through the call; no owner window.
        let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND) };
        answer == IDYES
    }
    #[cfg(not(windows))]
    {
        let _ = gone;
        false
    }
}

/// The lines `NAME=value` of the menu's file.
fn parse_menu(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| {
            k.starts_with("OCHIN_") && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
        .collect()
}

/// The settings of a start and whether it is the Series S profile: the
/// options, what the menu saved over them (`menu`), `--set` over both.
/// `streamline`: the folder with NVIDIA's files, if there is one.
fn settings(o: &Play, menu: &[(String, String)], streamline: Option<&Path>) -> (BTreeMap<String, String>, bool) {
    let saved = |k: &str| menu.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // F1's ULTRA PERFORMANCE: the cheapest of everything, whatever the other rows say.
    let preset = saved(PRESET).filter(|p| PRESETS.contains(p));
    let ultra = preset.map_or(saved(ULTRA) == Some("1"), |p| p == "ultra");
    let series_s = ultra || saved("OCHIN_MENU_CONSOLE").map_or(o.series_s, |c| c == "series-s");
    let res = saved("OCHIN_MENU_RES").filter(|r| RESOLUTIONS.contains(r)).unwrap_or(&o.res);
    let saved_dlss = saved("OCHIN_MENU_DLSS").filter(|d| DLSS_MODES.contains(d));
    let mut dlss = saved_dlss.unwrap_or(&o.dlss);
    // Series S picture: the scene's size, which with DLSS on is its mode (the menu keeps the
    // two matched); not saved yet, it is the DLSS mode's. DLAA has none (`S_SIZES`): 720.
    let s_res = (if ultra { Some("540") } else { saved("OCHIN_MENU_S_RES") })
        .and_then(|r| S_SIZES.iter().find(|(h, _)| *h == r))
        .or_else(|| S_SIZES.iter().find(|(_, m)| *m == dlss))
        .map_or("720", |(h, _)| *h);
    if ultra {
        // DLSS's upscaling makes 960x540 the scene; without NVIDIA's files the start falls
        // back to the game's own 1280x720 (the other sizes need DLSS). Not 640x360: there the
        // player's arms turn black and back every few frames (2026-11-30, RTX 5070).
        dlss = "performance";
    }
    if series_s
        && dlss != "off"
        && let Some((_, mode)) = S_SIZES.iter().find(|(h, _)| *h == s_res)
    {
        dlss = *mode;
    }
    // 0: off; 2 to 6: that many frames shown for each one rendered (1, from an older file: 2).
    let (mut framegen, mut times) = (o.framegen.is_some(), o.framegen.unwrap_or(2));
    if let Some(saved) = saved("OCHIN_MENU_FRAMEGEN") {
        let n = saved.parse::<u32>().ok().filter(|n| (1..=6).contains(n));
        framegen = n.is_some();
        if let Some(n) = n.filter(|n| *n >= 2) {
            times = n;
        }
    }
    let fg_type = saved("OCHIN_MENU_FG_TYPE").filter(|t| FG_TYPES.contains(t)).unwrap_or(&o.fg_type);
    let pc_fsr = fg_type == "fsr4";
    let fps = saved("OCHIN_MENU_FPS")
        .and_then(|f| f.parse::<u32>().ok())
        .filter(|f| (1..=1000).contains(f))
        .unwrap_or(o.fps);

    let mut s: BTreeMap<String, String> = SETTINGS.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    if !series_s {
        match res {
            "1440" => set("OCHIN_NATIVE_1440P", "1"),
            "1080to1440" => set("OCHIN_RENDER_1080P", "1"),
            _ => {}
        }
    }
    let (mut dlss_on, mut framegen_x) = (false, None);
    if pc_fsr {
        set("OCHIN_PC_FSR", "1");
        set("OCHIN_DLSS_MODE", "quality");
    }
    if !pc_fsr && dlss != "off"
        && let Some(dir) = streamline
    {
        dlss_on = true;
        set("OCHIN_DLSS", "1");
        set("OCHIN_DLSS_MODE", dlss);
        set("OCHIN_STREAMLINE_DIR", &dir.to_string_lossy());
        if framegen {
            framegen_x = Some(times);
        } else if o.framegen_ready && !o.no_framegen_ready {
            framegen_x = Some(0); // ready, off
        }
        if let Some(x) = framegen_x {
            set("OCHIN_FRAMEGEN", "1");
            set("OCHIN_FRAMEGEN_X", &x.to_string());
            // Frame generation takes 1.5 to 2 GB of the card's memory, which the layer
            // otherwise fills with textures: on from the start it is left a fifth of the
            // budget; ready but off, a little less is held back.
            set("OCHIN_TEXTURE_ROOM_PERCENT", if framegen { "80" } else { "86" });
            set("OCHIN_FRAMEGEN_ROOM_RESERVE", "1");
            // On from the start: the textures placed while the world loads stop earlier
            // still, for what comes onto the card after them (`pool::park_card_target`).
            if framegen {
                set("OCHIN_TEX_PARK_LESS_MB", "2300");
            }
        }
    }
    // AMD FSR 3 frame generation, made ready as DLSS frame generation is: auto, the layer uses
    // it only where DLSS frame generation does not run; fsr, DLSS frame generation is not asked.
    // The layer checks the files and the card and says at the start what runs and why not.
    // Only with DLSS upscaling on (not DLAA, which runs at native resolution): it never runs
    // without DLSS's upscaling, and made ready without it (the
    // title's FidelityFX then left with AMD's files) the title stopped during the boot screens
    // (0x80000003 at +0x2219650, or exit code 3; #331, #459: --no-framegen-ready avoided it).
    let wants_fg = framegen || o.framegen_ready && !o.no_framegen_ready;
    if (pc_fsr || dlss_on && dlss != "dlaa" && fg_type != "dlss") && wants_fg {
        set("OCHIN_FSR_FRAMEGEN", if pc_fsr { "4" } else { "1" });
        if matches!(fg_type, "fsr" | "fsr4") {
            s.remove("OCHIN_FRAMEGEN");
        }
        let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
        let x = *framegen_x.get_or_insert(if framegen { times } else { 0 });
        set("OCHIN_FRAMEGEN_X", &x.to_string());
        if !s.contains_key("OCHIN_TEXTURE_ROOM_PERCENT") {
            s.insert("OCHIN_TEXTURE_ROOM_PERCENT".to_owned(), if framegen { "80" } else { "86" }.to_owned());
            s.insert("OCHIN_FRAMEGEN_ROOM_RESERVE".to_owned(), "1".to_owned());
        }
    }
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    set("OCHIN_FRAME_INTERVAL_US", &(1_000_000.0 / f64::from(fps)).round().to_string());
    for (k, v) in menu.iter().filter(|(k, _)| !k.starts_with("OCHIN_MENU_")) {
        if k == "OCHIN_TEXTURE_ROOM_PERCENT" {
            s.remove("OCHIN_FRAMEGEN_ROOM_RESERVE");
        }
        if v.is_empty() {
            s.remove(k);
        } else {
            s.insert(k.clone(), v.clone());
        }
    }
    // One row for both kinds of ray tracing; `--set` below still sets either.
    if let Some(rt) = saved(RT).filter(|r| ["off", "software", "hardware"].contains(r)) {
        s.remove("OCHIN_BVH_BUILDER");
        s.remove("OCHIN_HW_RT");
        match rt {
            "software" => drop(s.insert("OCHIN_BVH_BUILDER".to_owned(), "1".to_owned())),
            "hardware" => drop(s.insert("OCHIN_HW_RT".to_owned(), "1".to_owned())),
            _ => {}
        }
    }
    // (`--set VICTORY_X=1`, the name from before the rename, sets `OCHIN_X`: scripts keep working.)
    let more: Vec<String> = o.more.iter().map(|m| ochin_core::renamed::new_names(m)).collect();
    for (k, v) in more.iter().filter_map(|m| m.split_once('=')) {
        if k.trim() == "OCHIN_TEXTURE_ROOM_PERCENT" {
            s.remove("OCHIN_FRAMEGEN_ROOM_RESERVE");
        }
        s.insert(k.trim().to_owned(), v.trim().to_owned());
    }
    if ultra {
        // Over the rows and `--set`: every pass that costs and can go, goes.
        for k in ULTRA_OFF {
            s.remove(*k);
        }
        s.insert("OCHIN_LEAVE_OUT".to_owned(), ULTRA_LEAVE_OUT.to_owned());
        // The memory it keeps under: 6 GB of the card, 12 GB of the PC.
        // (A limit the player saved stays theirs: on a card of 32 GB ULTRA's 6 GB read as
        // "VIDEO MEMORY FULL 6.0 OF 6.0" with nothing to change it, codeberg #10.)
        for (k, v) in ULTRA_MEMORY {
            s.entry((*k).to_owned()).or_insert_with(|| (*v).to_owned());
        }
    }
    // For the menu: what it shows as the current choices.
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    set(ULTRA, if ultra { "1" } else { "0" });
    set(PRESET, if ultra { "ultra" } else { preset.unwrap_or("custom") });
    let rt = if s.get("OCHIN_HW_RT").is_some_and(|v| v == "1") {
        "hardware"
    } else if s.get("OCHIN_BVH_BUILDER").is_some_and(|v| v == "1") {
        "software"
    } else {
        "off"
    };
    s.insert(RT.to_owned(), rt.to_owned());
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    set("OCHIN_MENU_CONSOLE", if series_s { "series-s" } else { "series-x" });
    set("OCHIN_MENU_RES", res);
    set("OCHIN_MENU_S_RES", if dlss_on { s_res } else { "720" });
    // A failed SDK download disables the runtime for this start. F1 still edits the saved mode.
    set("OCHIN_MENU_DLSS", if dlss_on { dlss } else { saved_dlss.unwrap_or("off") });
    let menu_framegen = if pc_fsr && framegen { times } else { framegen_x.unwrap_or(0) };
    set("OCHIN_MENU_FRAMEGEN", &menu_framegen.to_string());
    set("OCHIN_MENU_FG_TYPE", fg_type);
    set("OCHIN_MENU_FPS", &fps.to_string());
    if !dlss_on {
        let mut off = Vec::new();
        if fg_type != "dlss" && (framegen || o.framegen_ready && !o.no_framegen_ready) {
            off.push("FRAME GEN OFF: DLSS IS OFF (FSR 3 NEEDS DLSS'S UPSCALING)");
        }
        if series_s && s_res != "720" {
            off.push("SERIES S PICTURE SET BACK TO 1280X720: OTHER SIZES NEED DLSS");
        }
        if !off.is_empty() {
            set(NO_DLSS_NOTE, &off.join("\n"));
        }
    }
    (s, series_s)
}

/// `year-month-day-hour-minute-second` (UTC) of `seconds` since 1970.
fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // (Howard Hinnant's civil-from-days.)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// A new log file's name under `logs`, the ten newest of ours kept. The
/// process id is part of it: two starts in one second (a test beside a
/// player's own start, 2026-11-26) had the same name, and one of them was
/// left without a log.
fn log_file(logs: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(logs).with_context(|| format!("creating {}", logs.display()))?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // ("play-": the name before 2026-11-27; it sorts first, so goes first.)
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(LOG_PREFIX) || n.to_string_lossy().starts_with("play-")))
        .collect();
    old.sort();
    for gone in old.iter().rev().skip(9) {
        let _ = std::fs::remove_file(gone);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Ok(logs.join(format!("{LOG_PREFIX}{}-{}.log", stamp(now), std::process::id())))
}

/// The start of the built-in launcher's log names (scripts\play-nvidia.ps1's
/// are `darner-nvidia-<date>-<time>.log`, kept apart from these).
const LOG_PREFIX: &str = "ochin-nvidia-play-";

/// Runs the fetcher: NVIDIA's files from NVIDIA's GitHub into `to`.
fn fetch(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-nvidia-sdks.ps1");
    std::fs::write(&script, FETCH).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && has_streamline(&to.join("Streamline").join("bin").join("x64")),
        "NVIDIA's files did not arrive (see above); the title runs without DLSS and frame generation"
    );
    Ok(())
}

/// Where new builds are posted: the exe is not attached to releases (the
/// repository host's download quota), only announced there.
const DOWNLOAD_AT: &str = "https://fluxer.gg/tvbi7U5D";
/// The newest release's tag, from the repository host's public API (no file is downloaded).
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/washingtonrbo/ochin-nvidia/releases/latest";

/// The release tag a build name stands on: `v2026.12.02.01-3` (three commits
/// after the tag) is `v2026.12.02.01`; a name that is no release tag (a
/// commit, a test build) has none, and is never told to update.
fn release_of(build: &str) -> Option<&str> {
    let (tag, since) = build.split_once('-').unwrap_or((build, "0"));
    if since.is_empty() || !since.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = tag.strip_prefix('v')?;
    let parts: Vec<&str> = digits.split('.').collect();
    (parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then_some(tag)
}

/// Whether `latest` (a release tag) is newer than the release `build` stands on.
/// Tags are `vYYYY.MM.DD.NN` with fixed widths, so they compare as text.
fn newer_release<'a>(build: &str, latest: &'a str) -> Option<&'a str> {
    let ours = release_of(build)?;
    let theirs = release_of(latest)?;
    (theirs.len() == ours.len() && theirs > ours).then_some(theirs)
}

/// The `tag_name` of the API's release JSON.
fn tag_name(json: &str) -> Option<&str> {
    let at = json.find("\"tag_name\"")? + "\"tag_name\"".len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(&rest[..rest.find('"')?])
}

/// Looks up the newest release in the background while the game starts, and when it is
/// newer than this build says so in the console and at the top of the picture (the start
/// notice is put together at the first frame, long after the answer comes). One small
/// request for the release's name, with Windows' own curl.exe and a 5 s limit; nothing is
/// downloaded or sent but the request. `OCHIN_UPDATE_CHECK=0` turns it off.
fn check_for_update() {
    if std::env::var("OCHIN_UPDATE_CHECK").is_ok_and(|v| v.trim() == "0") || release_of(ochin_hle::start_notice::BUILD).is_none() {
        return;
    }
    std::thread::spawn(|| {
        let mut curl = std::process::Command::new("curl.exe");
        curl.args(["-s", "-f", "--max-time", "5", "-H", "Accept: application/json", LATEST_RELEASE_API]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            curl.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let Ok(out) = curl.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output() else { return };
        let json = String::from_utf8_lossy(&out.stdout);
        let Some(newer) = tag_name(&json).and_then(|latest| newer_release(ochin_hle::start_notice::BUILD, latest)) else { return };
        println!("A newer Darner is out: {newer} (this is {}). Get it from {DOWNLOAD_AT}", ochin_hle::start_notice::BUILD);
        let line = format!("NEW VERSION {newer} IS OUT: {}", DOWNLOAD_AT.trim_start_matches("https://").to_ascii_uppercase());
        ochin_hle::start_notice::add(&[&line]);
    });
}

/// `darner get-dlss`.
pub(crate) fn get_dlss() -> Result<()> {
    let to = nvidia_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch(&to)
}

/// Asks once, at a start without NVIDIA's files, whether to fetch them.
/// `picked`: DLSS was turned on in the F1 menu, which says they are fetched at
/// the next start: they are, without asking, also after an earlier "no"
/// (players who said no and later picked DLSS in F1 saw it turn off again at
/// every start, #514).
fn offer_dlss(picked: bool) {
    let Ok(to) = nvidia_home() else { return };
    if picked {
        println!("DLSS was picked in the F1 menu: fetching NVIDIA's DLSS and frame generation files from");
        println!("github.com/NVIDIA-RTX/Streamline (NVIDIA's own, under NVIDIA's licences; about 70 MB, once).");
        let _ = std::fs::remove_file(to.join("declined"));
        if let Err(e) = fetch(&to) {
            println!("{e:#}");
        }
        return;
    }
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        println!("No NVIDIA files: running without DLSS and frame generation (`darner get-dlss` fetches them).");
        return;
    }
    println!("NVIDIA's DLSS and frame generation files are not on this PC yet. They are NVIDIA's own,");
    println!("under NVIDIA's licences, and come from github.com/NVIDIA-RTX/Streamline (about 70 MB, once).");
    print!("Download them now? [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_ascii_lowercase().starts_with('n') {
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::write(&declined, "asked once; `darner get-dlss` fetches them\r\n");
        println!("Not downloaded. `darner get-dlss` does it later; the title runs with its own upscaling.");
    } else if let Err(e) = fetch(&to) {
        println!("{e:#}");
    }
}

/// Runs the AMD fetcher: AMD's FSR 3 files from AMD's GitHub into `to`.
fn fetch_fsr(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-amd-fsr.ps1");
    std::fs::write(&script, FETCH_FSR).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && has_fsr(to),
        "AMD's files did not arrive (see above); the title runs without FSR 3 frame generation"
    );
    Ok(())
}

/// `darner get-fsr`.
pub(crate) fn get_fsr() -> Result<()> {
    let to = amd_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch_fsr(&to)
}

/// Asks once, at a start that would use FSR 3 without AMD's files, whether to fetch them.
fn offer_fsr(card: &str) {
    let Ok(to) = amd_home() else { return };
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        println!("No AMD FSR 3 files: frame generation stays off on this card (`darner get-fsr` fetches them).");
        return;
    }
    if card.is_empty() {
        println!("FSR 3 frame generation is chosen, and AMD's files for it are not on this PC yet.");
    } else {
        println!("This card ({card}) has no DLSS frame generation (it needs an RTX 40 or later), but AMD's");
        println!("FSR 3 frame generation runs on it (2x). AMD's files for it are not on this PC yet.");
    }
    println!("They are AMD's own, under AMD's licence, and come from github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK");
    println!("(about 30 MB, once).");
    print!("Download them now? [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_ascii_lowercase().starts_with('n') {
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::write(&declined, "asked once; `darner get-fsr` fetches them\r\n");
        println!("Not downloaded. `darner get-fsr` does it later; the title runs without frame generation.");
    } else if let Err(e) = fetch_fsr(&to) {
        println!("{e:#}");
    }
}

/// `scripts\get-mfg-unlocker.ps1`, run by Windows PowerShell.
const FETCH_MFG: &str = include_str!("../../../scripts/get-mfg-unlocker.ps1");

/// The mod's DLL, under its own name: loaded by this program (main.rs, [`load_mfg`]), not by
/// Windows in place of one of its own, so nothing is renamed or put beside the game.
const MFG_DLL: &str = "MFGUnlocker.dll";

/// Where `darner get-mfg` puts MFG Unlocker.
fn mfg_home() -> Result<PathBuf> {
    Ok(home()?.join("mfg-unlocker"))
}

/// A GeForce RTX of the 20 or 30 series ("NVIDIA GeForce RTX 3080", "... RTX 2060 SUPER"): DLSS
/// runs, DLSS Frame Generation only with MFG Unlocker. (Its model number is read as the layer
/// reads it, past a mark in the name.) Not the workstation cards: an "RTX 2000 Ada Generation"
/// runs DLSS Frame Generation itself (#312).
fn older_rtx(name: &str) -> bool {
    ochin_hle::streamline::rtx_generation(name).is_some_and(|(series, workstation)| !workstation && matches!(series, 20 | 30))
}

/// Runs the fetcher: MFG Unlocker from its author's GitHub release into `to`.
fn fetch_mfg(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-mfg-unlocker.ps1");
    std::fs::write(&script, FETCH_MFG).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && to.join(MFG_DLL).is_file(),
        "MFG Unlocker did not arrive (see above); the game runs without it"
    );
    Ok(())
}

/// `darner get-mfg`: fetches it (F1's MFG UNLOCKER turns it on).
pub(crate) fn get_mfg() -> Result<()> {
    let to = mfg_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch_mfg(&to)?;
    println!("Turn it on in the game: F1, MFG UNLOCKER, ON (or `darner play --set OCHIN_MFG_UNLOCKER=1`).");
    Ok(())
}

/// Asks once, on an RTX 20 or 30 card, whether to turn MFG Unlocker on. No is the default: it is
/// someone else's mod, NVIDIA does not support what it does, and it was not tested here.
/// `true`: turned on (saved in `menu_file`, as the F1 menu would).
fn offer_mfg(card: &str, menu_file: &Path) -> bool {
    let Ok(to) = mfg_home() else { return false };
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        return false;
    }
    println!("This card ({card}) runs DLSS, but NVIDIA's DLSS frame generation only on RTX 40 and later.");
    println!("MFG Unlocker, someone else's mod (github.com/dashdogy/MFG-Unlocker, MIT licence, about 5 MB),");
    println!("unlocks it on RTX 20 and 30 cards. NVIDIA does not support that, and it was not tested with");
    println!("this game. On, it is downloaded now and loaded by ochin-nvidia.exe at every start with DLSS frame");
    println!("generation on or ready; F1, MFG UNLOCKER turns it off again. Off, the game uses AMD's FSR 3");
    println!("frame generation (2x) on this card.");
    print!("Turn MFG Unlocker on? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    let _ = std::fs::create_dir_all(&to);
    if !answer.trim().to_ascii_lowercase().starts_with('y') {
        let _ = std::fs::write(&declined, "asked once; F1, MFG UNLOCKER turns it on\r\n");
        println!("Left off. F1, MFG UNLOCKER turns it on later.");
        return false;
    }
    let mut text = std::fs::read_to_string(menu_file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str("\r\n");
    }
    text.push_str("OCHIN_MFG_UNLOCKER=1\r\n");
    if let Err(e) = std::fs::write(menu_file, text) {
        println!("Could not save the choice ({e}); on for this start only.");
    }
    true
}

/// What FORCE 3X ON RTX 40 turns on in the start's settings: MFG Unlocker, and 3x frame
/// generation where it is on at 2x (off stays off; 4x to 6x stay).
fn force_mfg(s: &mut std::collections::BTreeMap<String, String>) {
    s.insert("OCHIN_MFG_UNLOCKER".to_owned(), "1".to_owned());
    if s.get("OCHIN_FRAMEGEN_X").is_some_and(|x| x == "2") {
        s.insert("OCHIN_FRAMEGEN_X".to_owned(), "3".to_owned());
        s.insert("OCHIN_MENU_FRAMEGEN".to_owned(), "3".to_owned());
    }
}

/// With MFG Unlocker on: the DLL, fetched first where it is missing (no question: turning it on
/// was the choice). `None`: not there (the reason said).
fn mfg_dll() -> Option<PathBuf> {
    let to = mfg_home().ok()?;
    let dll = to.join(MFG_DLL);
    if !dll.is_file() {
        println!("MFG UNLOCKER is on and not on this PC yet: downloading it.");
        if let Err(e) = fetch_mfg(&to) {
            println!("{e:#}");
            return None;
        }
    }
    Some(dll)
}

/// Whether a start with these settings loads MFG Unlocker: on (F1, MFG UNLOCKER), with DLSS frame
/// generation on or made ready (`OCHIN_FRAMEGEN=1`), the one thing it unlocks. Without that
/// (off, AMD's FSR 3 picked, or no DLSS) it would only be someone else's hooks in the game's
/// DirectX, for nothing: on an RTX 3060 with frame generation off, black and glitching textures
/// went away once it was off (#955).
fn mfg_loaded(s: &BTreeMap<String, String>) -> bool {
    let on = |k: &str| s.get(k).is_some_and(|v| v.trim() == "1");
    on("OCHIN_MFG_UNLOCKER") && on("OCHIN_FRAMEGEN")
}

/// Loads MFG Unlocker's DLL into this process, before the layer makes its device or loads
/// Streamline: it wraps NVIDIA's frame generation from there, as it would loaded by Windows in
/// place of `winmm.dll`. It writes its own logs and settings (`RTXMFG-...`) beside the program;
/// Backspace opens its menu.
fn load_mfg_dll(dll: &Path) {
    match ochin_hle::streamline::load_mod("MFG Unlocker (F1, MFG UNLOCKER)", dll) {
        Ok(()) => println!("MFG Unlocker loaded ({}). Backspace opens its menu.", dll.display()),
        Err(code) => println!("MFG Unlocker did not load (Windows error {code}): running without it."),
    }
}

/// Loads MFG Unlocker (`OCHIN_MFG_UNLOCKER_DLL`, set by [`prepare`] with the option on).
pub(crate) fn load_mfg() {
    let Some(dll) = std::env::var_os("OCHIN_MFG_UNLOCKER_DLL").filter(|v| !v.is_empty()).map(PathBuf::from) else {
        return;
    };
    load_mfg_dll(&dll);
}

/// The same for `darner run` (what `scripts\play-nvidia.ps1` and the Steam program that runs
/// it start): that launcher only puts the F1 menu's `OCHIN_MFG_UNLOCKER=1` into the
/// environment and never named the DLL — that was `darner play`'s doing — so the mod was on in
/// the settings and never loaded in a game started from the script. Loaded under the condition
/// `darner play` uses (#955, #1089: with `OCHIN_FRAMEGEN=1`, the one thing it unlocks), and
/// with that off it is left out and not fetched either; the reason is said in this window and in
/// the start's log.
pub(crate) fn load_mfg_from_menu() {
    let on = |k: &str| std::env::var(k).is_ok_and(|v| v.trim() == "1");
    if !on("OCHIN_MFG_UNLOCKER") {
        return;
    }
    if !on("OCHIN_FRAMEGEN") {
        println!("MFG Unlocker is on but not loaded: this start has no DLSS frame generation (off, or");
        println!("AMD's FSR 3 picked), the one thing it unlocks. A start with it on or ready loads it.");
        return;
    }
    if let Some(dll) = mfg_dll() {
        load_mfg_dll(&dll);
    }
}

/// Loads every mod DLL of `%LOCALAPPDATA%\darner\mods`, by name, after MFG Unlocker's own
/// slot: mods that are not it, in their own place, each named in the log. A DLL that does not
/// load says so and costs the run nothing.
pub(crate) fn load_mods() {
    let Some(dir) = home().ok().map(|h| h.join("mods")) else {
        return;
    };
    let Ok(listed) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut dlls: Vec<PathBuf> = listed
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")))
        .collect();
    dlls.sort();
    for dll in dlls {
        let name = dll.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match ochin_hle::streamline::load_mod(&format!("mod {name} (darner\\mods)"), &dll) {
            Ok(()) => println!("Mod {name} loaded ({}).", dll.display()),
            Err(code) => println!("Mod {name} did not load (Windows error {code}): running without it."),
        }
    }
}

/// `D3D12` beside this program: where Windows looks for Microsoft's newer
/// Direct3D 12 runtime (main.rs's `D3D12SDKPath`).
fn d3d12_dir() -> Result<PathBuf> {
    let program = std::env::current_exe().context("this program's own path")?;
    Ok(program.parent().map(Path::to_path_buf).unwrap_or_default().join("D3D12"))
}

/// The highest shader model the game's GPU runs, and that GPU's name, asked by
/// a process of our own (`darner shader-model`: a process keeps the first
/// Direct3D 12 runtime it loads, and this one is yet to choose). `None`: no
/// answer.
fn shader_model() -> Option<((u32, u32), Option<String>)> {
    let program = std::env::current_exe().ok()?;
    let out = std::process::Command::new(program)
        .arg("shader-model")
        .env_remove("OCHIN_LOG_FILE")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    read_shader_model(&String::from_utf8_lossy(&out.stdout))
}

/// Whether the game's card runs DXR 1.1, asked by a process of our own (`darner hardware-rt`,
/// for the same reason as [`shader_model`]). `false` when it cannot tell.
#[cfg(windows)]
fn card_has_hardware_rt() -> bool {
    let Ok(program) = std::env::current_exe() else { return false };
    std::process::Command::new(program)
        .arg("hardware-rt")
        .env_remove("OCHIN_LOG_FILE")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).lines().any(|l| l.trim() == "dxr 1.1"))
}

/// The F1 menu's RAY TRACING (`OCHIN_BVH_BUILDER=1`) on the card's ray tracing cores where it
/// has them (`OCHIN_HW_RT=1`, which turns the title's own builder off): unless
/// `OCHIN_HW_RT` was given either way, or `OCHIN_RT_HARDWARE=0`. On an RTX 5080, roaming
/// with ray tracing at native 1440p, the shaders' walk (the builder) gave 16.3 and 12.1 fps with
/// 375 and 595 frames over 50 ms per 1,000, the card full, against 28.3 and 27.7 fps with 29 and
/// 34 on the cores. `card` says whether the game's card runs DXR 1.1; it is asked only when this
/// could apply. Whether it did.
fn prefer_hardware_rt(s: &mut BTreeMap<String, String>, card: impl FnOnce() -> bool) -> bool {
    let on = |k: &str| s.get(k).is_some_and(|v| v == "1");
    if !on("OCHIN_BVH_BUILDER") || s.contains_key("OCHIN_HW_RT") || s.get("OCHIN_RT_HARDWARE").is_some_and(|v| v == "0") {
        return false;
    }
    if !card() {
        return false;
    }
    s.insert("OCHIN_HW_RT".to_owned(), "1".to_owned());
    true
}

/// [`prefer_hardware_rt`] on this process's environment, before the title starts: the one place
/// both launchers go through (`darner play` and scripts\play-nvidia.ps1's `darner run`), and
/// before anything reads `OCHIN_HW_RT` (the HLE module list, the translator).
#[cfg(windows)]
pub(crate) fn prefer_hardware_rt_env() {
    let names = ["OCHIN_BVH_BUILDER", "OCHIN_HW_RT", "OCHIN_RT_HARDWARE"];
    let mut s: BTreeMap<String, String> =
        names.iter().filter_map(|&k| std::env::var(k).ok().map(|v| (k.to_owned(), v))).collect();
    if prefer_hardware_rt(&mut s, card_has_hardware_rt) {
        // SAFETY: before the title starts, from the thread that starts it; nothing has read the
        // switch yet (`ochin_gpu::hwrt::requested` reads it once, at the HLE module list).
        unsafe { std::env::set_var("OCHIN_HW_RT", "1") };
        println!("Ray tracing runs on this card's ray tracing cores (OCHIN_HW_RT=1; OCHIN_RT_HARDWARE=0: in shaders).");
    }
}

/// What `darner shader-model` printed: the model (the last line with a dot) and the card it
/// asked (its `card ...` line), so that a refusal names the card it measured (#1035).
fn read_shader_model(text: &str) -> Option<((u32, u32), Option<String>)> {
    let (major, minor) = text.lines().rev().find_map(|l| l.trim().split_once('.'))?;
    let card = text.lines().find_map(|l| l.trim().strip_prefix("card ")).map(str::trim).filter(|c| !c.is_empty());
    Some(((major.parse().ok()?, minor.parse().ok()?), card.map(str::to_owned)))
}

/// Runs the fetcher: Microsoft's D3D12Core.dll from nuget.org into `to`.
fn fetch_d3d12(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {} (beside ochin-nvidia.exe)", to.display()))?;
    let script = std::env::temp_dir().join(format!("ochin-get-d3d12-{}.ps1", std::process::id()));
    std::fs::write(&script, FETCH_D3D12).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && to.join("D3D12Core.dll").is_file(),
        "Microsoft's Direct3D 12 runtime did not arrive (see above)"
    );
    Ok(())
}

/// `darner get-d3d12`.
pub(crate) fn get_d3d12() -> Result<()> {
    fetch_d3d12(&d3d12_dir()?)
}

/// Makes sure the GPU runs the translated shaders' model (6.6) before the
/// title starts: where Windows' own Direct3D 12 does not (Windows 10),
/// Microsoft's newer runtime is fetched beside this program, after asking.
/// Below 6.6 every pipeline is refused and the title closes within seconds,
/// so a start that still cannot run it stops here, saying why.
///
/// On Windows 10 the runtime is fetched even where its own reports 6.6 or
/// more (an up-to-date driver says 6.8): Windows 10's own Direct3D 12
/// refuses the root signatures the translated shaders need (descriptor
/// heaps indexed directly), and the title closed a second after its first
/// frame (2026-11-27, Windows 10 21H2 LTSC with an RTX 4060, issue #290;
/// #123 and discussion #186 found the same refusal).
///
/// Under Wine and Proton nothing is checked or fetched: Wine says Windows 10,
/// but its Direct3D 12 is vkd3d-proton, which never loads Microsoft's
/// D3D12Core.dll and takes those root signatures (and the fetcher needs a
/// PowerShell that Proton does not have, so it asked at every start).
fn check_shader_model() -> Result<()> {
    if crate::on_wine() {
        return Ok(());
    }
    let needed = ochin_hle::streamline::SHADER_MODEL_NEEDED;
    // None: no device was made at all (Windows 10 22H2 with main.rs's D3D12SDKVersion and no
    // D3D12\ beside ochin-nvidia.exe), so there is no shader model to answer: fetch as below 6.6.
    let asked = shader_model();
    let on = asked.as_ref().and_then(|(_, card)| card.as_deref()).map(|c| format!(" on {c}")).unwrap_or_default();
    let found = asked.map(|(model, _)| model);
    let to = d3d12_dir()?;
    let had = to.join("D3D12Core.dll").is_file();
    let windows_10 = !had && crate::windows_build().is_some_and(|build| build < 22000);
    if found.is_some_and(|found| found >= needed) && !windows_10 {
        return Ok(());
    }
    if !had {
        match found {
            Some(found) if found < needed => {
                println!("This PC's Direct3D 12 runs shader model {}.{}{on}, and the game's translated shaders need 6.6.", found.0, found.1);
                println!("Windows 10's own Direct3D 12 stops at 6.5; Microsoft's newer runtime (the D3D12 Agility SDK)");
                println!("runs 6.6.");
            }
            Some(_) => {
                println!("This is Windows 10: its own Direct3D 12 refuses root signatures the game's translated shaders");
                println!("need, and the game would close at the start. Microsoft's newer runtime (the D3D12 Agility SDK)");
                println!("takes them.");
            }
            None => {
                println!("No Direct3D 12 device could be made with this PC's own runtime, and the game's translated");
                println!("shaders need shader model 6.6. Microsoft's newer runtime (the D3D12 Agility SDK) runs 6.6.");
            }
        }
        println!("It is Microsoft's own, under Microsoft's licence, from nuget.org (about 22 MB, once),");
        println!("and goes into {}.", to.display());
        let yes = if std::io::stdin().is_terminal() {
            print!("Download it now? [Y/n] ");
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            !answer.trim().to_ascii_lowercase().starts_with('n')
        } else {
            true
        };
        if yes {
            match fetch_d3d12(&to) {
                Ok(()) => {
                    // This process is yet to load Direct3D 12: it asks for the file now there.
                    crate::match_d3d12_core();
                    match shader_model().map(|(model, _)| model) {
                        Some(now) if now >= needed => {
                            println!("Shader model {}.{} with Microsoft's runtime. Starting the game.", now.0, now.1);
                            return Ok(());
                        }
                        Some(now) => {
                            println!("With Microsoft's runtime the GPU{on} still runs shader model {}.{}.", now.0, now.1);
                        }
                        None => println!("With Microsoft's runtime still no Direct3D 12 device could be made."),
                    }
                }
                Err(e) => println!("{e:#}"),
            }
        }
    }
    if found.is_some_and(|found| found >= needed) {
        println!("Starting with Windows 10's own Direct3D 12: the game may close at the start.");
        println!("`darner get-d3d12` fetches Microsoft's newer runtime later.");
        return Ok(());
    }
    // No answer either way: the start goes on, as it always did, and the host's log says why.
    let Some(now) = shader_model().map(|(model, _)| model).or(found) else { return Ok(()) };
    if now >= needed {
        return Ok(());
    }
    anyhow::bail!(
        "this PC's Direct3D 12 runs shader model {}.{}{on}, and the game needs 6.6: every shader would be \
         refused and the game would close at once. {}",
        now.0,
        now.1,
        if to.join("D3D12Core.dll").is_file() {
            runtime_in_place_advice(crate::windows_build())
        } else {
            "`darner get-d3d12` fetches Microsoft's newer runtime into D3D12 beside ochin-nvidia.exe; \
             or use Windows 11"
                .to_owned()
        }
    )
}

/// What to do when Microsoft's runtime is beside ochin-nvidia.exe and the card still runs below 6.6,
/// on Windows `build`. Windows 10 loads that runtime only from version 1909 with its updates
/// (build 18363.1350, or 19041.789 for 2004 and 20H2; Microsoft's "Getting started with the
/// Agility SDK"), so there an older Windows is as likely as the driver: #1035 had the runtime
/// fetched and still 6.5, on a card whose driver runs 6.8.
fn runtime_in_place_advice(build: Option<u32>) -> String {
    match build {
        Some(build) if build < 22000 => format!(
            "Microsoft's newer runtime is in place (D3D12 beside ochin-nvidia.exe), and this Windows 10 \
             (build {build}) did not take it. Windows 10 loads it from version 1909 with its updates \
             (build 18363.1350, or 19041.789 for 2004 and 20H2; 1809 and LTSC 2019 not at all): \
             update Windows (Windows Update), or the graphics driver"
        ),
        _ => "Microsoft's newer runtime is in place (D3D12 beside ochin-nvidia.exe), so it is the graphics \
              driver: update it, or use Windows 11"
            .to_owned(),
    }
}

/// DLLs beside this program under the names of Windows' own that it loads (a
/// mod's proxy: MFG Unlocker as `winmm.dll` unlocks DLSS Frame Generation on
/// RTX 20 and 30 cards), for the log: a report then says what else ran.
fn mod_dlls(here: &Path) -> Vec<String> {
    const NAMES: [&str; 7] = ["winmm.dll", "version.dll", "dxgi.dll", "d3d12.dll", "xinput1_4.dll", "dinput8.dll", "winhttp.dll"];
    NAMES.iter().filter(|n| here.join(n).is_file()).map(|n| (*n).to_owned()).collect()
}

/// RAM and page file together, in GB, that the game needs at least: while it runs
/// foxhound's test PC commits about 48 GB in all (31 GB of RAM, the rest in its page
/// file), and past Windows' limit allocations fail and the title stops ("Failed to
/// allocate ...").
const MEMORY_NEEDED_GB: u64 = 52;

/// The most the page files may grow to, in MB, from `PagingFiles` ("path min max"
/// a file, in MB): `None` where Windows manages a size (it grows as needed:
/// `?:\pagefile.sys`, a path alone, or `0 0`) or an entry cannot be read; 0 with no
/// page file.
fn page_files_most_mb(files: &[String]) -> Option<u64> {
    let mut most = 0;
    for file in files {
        if file.starts_with('?') {
            return None;
        }
        // From the end: a path may hold spaces.
        let mut words = file.split_whitespace().rev();
        let (Some(max), Some(min), Some(_path)) = (words.next(), words.next(), words.next()) else { return None };
        let (Ok(min), Ok(max)) = (min.parse::<u64>(), max.parse::<u64>()) else { return None };
        if min == 0 && max == 0 {
            return None;
        }
        most += max;
    }
    Some(most)
}

/// The warning before a start where Windows can give programs less memory than
/// [`MEMORY_NEEDED_GB`] (`ram` bytes, the page files as [`page_files_most_mb`]
/// reads them); `None` where there is enough or Windows manages the page file's size.
/// (foxhound 0.2.0-pre.4's launcher asks before Play; this one says so and starts,
/// since its restarts open a console of their own where a question would wait.)
fn memory_warning(ram: u64, files: &[String]) -> Option<String> {
    let most_mb = page_files_most_mb(files)?;
    let ram_gb = ram as f64 / (1u64 << 30) as f64;
    let total_gb = ram_gb + most_mb as f64 / 1024.0;
    if total_gb >= MEMORY_NEEDED_GB as f64 {
        return None;
    }
    let file = if most_mb == 0 { "no page file".to_owned() } else { format!("a page file of at most {:.0} GB", most_mb as f64 / 1024.0) };
    let needed_mb = (MEMORY_NEEDED_GB as f64 - ram_gb).ceil() * 1024.0;
    Some(format!(
        "Windows can give programs at most {total_gb:.0} GB of memory on this PC: {ram_gb:.0} GB of RAM and {file}.\n\
         While the game runs it can take about 48 GB; when Windows runs out, the game stops, often with \"Failed to allocate\".\n\
         Fix: Start, type \"View advanced system settings\", then Performance: Settings, Advanced, Virtual memory: Change.\n\
         Tick \"Automatically manage paging file size for all drives\" (or set a maximum of at least {needed_mb:.0} MB),\n\
         then restart Windows."
    ))
}

/// The file that says this ochin-nvidia.exe (its bytes) had its first start, where
/// every shader was made before the game ran: `%LOCALAPPDATA%\darner\warmed\<hash>`.
/// `None`: the exe could not be read.
fn warmup_mark(home: &Path, program: &Path) -> Option<PathBuf> {
    mark_path(home, program).filter(|mark| !mark.is_file())
}

/// The warmed mark for this exe's bytes, there or not.
fn mark_path(home: &Path, program: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(program).ok()?;
    let hash = blake3::hash(&bytes).to_hex();
    Some(home.join("warmed").join(&hash.as_str()[..16]))
}

/// Keep paths as environment values when PowerShell starts the launcher again.
fn set_restart(
    settings: &mut BTreeMap<String, String>,
    program: &Path,
    exe: &Path,
    options: &Play,
) {
    settings.insert(
        "OCHIN_MENU_PLAY".to_owned(),
        program.to_string_lossy().into_owned(),
    );
    settings.insert(
        "OCHIN_MENU_EXE".to_owned(),
        exe.to_string_lossy().into_owned(),
    );
    // The title can change the process directory. Relative config paths must still
    // resolve from the directory in which the launcher was started.
    if let Ok(cwd) = std::env::current_dir() {
        settings.insert(
            "OCHIN_MENU_CWD".to_owned(),
            cwd.to_string_lossy().into_owned(),
        );
    }
    settings.insert("OCHIN_MENU_ARGS".to_owned(), restart_args(options));
}

/// What a start needs once its settings are in the environment.
pub(crate) struct Ready {
    pub(crate) exe: PathBuf,
    pub(crate) series_s: bool,
    /// The first start of this ochin-nvidia.exe: every shader is made before the
    /// game runs (`preload`), since the driver has none of them yet.
    pub(crate) warmup_mark: Option<PathBuf>,
    /// That mark's path even when it is there (`None` with the warm-up restart):
    /// a cache without made pipelines is preloaded too ([`preload_needed`]).
    pub(crate) preload_mark: Option<PathBuf>,
}

/// The mark to preload with: this exe's first start, or a shader cache whose
/// pipeline book has no host pipelines made from it (deleted by hand, cleared,
/// or of an earlier translator).
pub(crate) fn preload_needed(ready: &Ready) -> Option<PathBuf> {
    if ready.warmup_mark.is_some() {
        return ready.warmup_mark.clone();
    }
    // Not forced (user, 2026-11-30): a cache without made pipelines is preloaded only with
    // `OCHIN_FIRST_START_PRELOAD=1`; otherwise only F1's PRELOAD SHADERS preloads.
    if std::env::var("OCHIN_FIRST_START_PRELOAD").as_deref() != Ok("1") {
        return None;
    }
    let cfg = ochin_core::Config::load().ok()?;
    let empty = needs_pipelines(&cfg.cache_dir.join("pipelines"));
    if empty && ready.preload_mark.is_some() {
        println!("The shader cache has no pipelines made for this version: preloading shaders before the game starts.");
        println!("This can take a while.");
    }
    empty.then(|| ready.preload_mark.clone()).flatten()
}

/// The title's pipeline book is there (what a preload makes from) but no host
/// pipelines were made from it. Without a book a preload has nothing to make,
/// and the game records one as it plays.
fn needs_pipelines(pipelines: &Path) -> bool {
    fn made_in(dir: &Path) -> bool {
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                made_in(&e.path())
            } else {
                e.file_name().to_string_lossy().starts_with("host-pipelines.bin") && e.metadata().is_ok_and(|m| m.len() > 0)
            }
        })
    }
    pipelines.join("known-pipelines.bin").is_file() && !made_in(pipelines)
}

/// Finds the title, puts the settings into the environment and names the
/// log file (`OCHIN_LOG_FILE`). Called first thing, before any thread of
/// ours is started and before logging is set up.
pub(crate) fn prepare(o: &Play) -> Result<Ready> {
    let program = std::env::current_exe().context("this program's own path")?;
    let here = program.parent().map(Path::to_path_buf).unwrap_or_default();
    let exe = match &o.exe {
        Some(exe) => exe.clone(),
        None => [here.join(GAME), PathBuf::from(GAME)].into_iter().find(|p| p.is_file()).with_context(|| {
            format!(
                "no {GAME} beside this program ({}): put the program into your own dump's folder, \
                 or name the title's executable (`darner play <path to {GAME}>`)",
                here.display()
            )
        })?,
    };
    anyhow::ensure!(exe.is_file(), "no {}", exe.display());
    let exe =
        std::fs::canonicalize(&exe).map_or(exe, |canonical| without_verbatim_prefix(&canonical));

    check_shader_model()?;
    check_for_update();
    if let Some((ram, files)) = ochin_hle::streamline::ram_and_page_files()
        && let Some(warning) = memory_warning(ram, &files)
    {
        println!("{warning}");
    }

    let home = home()?;
    std::fs::create_dir_all(&home).with_context(|| format!("creating {}", home.display()))?;
    let menu_file = home.join("ochin-settings.txt");
    for line in migrate_settings(&menu_file) {
        println!("{line}");
    }
    let mut menu = parse_menu(&std::fs::read_to_string(&menu_file).unwrap_or_default());
    // Safe start: Shift held while starting leaves the saved picture choices out of this
    // start (the file is not changed), so a choice the PC cannot run (4K with hardware
    // ray tracing stopped before F1 could be opened, 2026-12-01) can be put right in F1.
    if safe_start() {
        menu.retain(|(k, _)| !SAFE_START_LEAVES_OUT.contains(&k.as_str()));
        println!("Safe start (Shift held): resolution, ray tracing, preset, frame generation, texture quality and the video memory limit are the defaults for this start. Change them in F1.");
    }
    let picked = menu.iter().rev().find(|(k, _)| k == "OCHIN_MENU_DLSS").map(|(_, v)| v.as_str());
    let (planned, _) = settings(o, &menu, Some(Path::new(".")));
    let uses_pc_fsr = planned.get("OCHIN_PC_FSR").is_some_and(|v| v == "1");
    if !uses_pc_fsr && planned.contains_key("OCHIN_DLSS") && streamline_dir(&here).is_none() {
        offer_dlss(picked.is_some_and(|d| DLSS_MODES.contains(&d)));
    }
    let streamline = streamline_dir(&here);
    let (mut s, series_s) = settings(o, &menu, streamline.as_deref());
    let no_dlss_note = s.remove(NO_DLSS_NOTE).unwrap_or_default();
    // Mouse and keyboard (F1, MOUSE AND KEYBOARD; ItsMK1/VIctory-MnK-patches, GPL-3.0): the
    // bindings in `bindings.ini` here, written with the defaults the first time; a
    // OCHIN_MNK_BINDINGS already set (--set) names another file.
    if s.get("OCHIN_MNK").is_some_and(|v| v == "1") && !s.contains_key("OCHIN_MNK_BINDINGS") {
        let file = home.join("bindings.ini");
        let _ = default_bindings(&file);
        if file.is_file() {
            println!("mouse/keyboard on: keys and sensitivity in {}", file.display());
            s.insert("OCHIN_MNK_BINDINGS".to_owned(), file.to_string_lossy().into_owned());
        }
    }
    // FSR 3 made ready: AMD's files, asked for only where they would be used (FSR 3 chosen,
    // or a card without DLSS Frame Generation).
    if s.contains_key("OCHIN_FSR_FRAMEGEN") || uses_pc_fsr {
        if !uses_pc_fsr && fidelityfx_dir(&here).is_none() {
            let chosen = s.get("OCHIN_MENU_FG_TYPE").is_some_and(|t| matches!(t.as_str(), "fsr" | "fsr4"));
            let card = ochin_hle::streamline::adapter_name().unwrap_or_default();
            if chosen || !ochin_hle::streamline::dlss_framegen_card(&card) {
                offer_fsr(if chosen { "" } else { &card });
            }
        }
        if let Some(dir) = fidelityfx_dir(&here) {
            s.insert("OCHIN_FIDELITYFX_DIR".to_owned(), dir.to_string_lossy().into_owned());
        }
    }
    // MFG Unlocker (F1, MFG UNLOCKER): DLSS frame generation on RTX 20 and 30 cards. Asked once
    // on such a card with DLSS on, where the choice was never made and no mod DLL is beside us.
    let mods = mod_dlls(&here);
    if s.contains_key("OCHIN_DLSS")
        && !menu.iter().any(|(k, _)| k == "OCHIN_MFG_UNLOCKER")
        && !s.contains_key("OCHIN_MFG_UNLOCKER")
        && mods.is_empty()
        && let Some(card) = ochin_hle::streamline::adapter_name().filter(|c| older_rtx(c))
        && offer_mfg(&card, &menu_file)
    {
        s.insert("OCHIN_MFG_UNLOCKER".to_owned(), "1".to_owned());
    }
    // F1's FORCE 3X ON RTX 40 (`OCHIN_FORCE_MFG_RTX40=1`): MFG Unlocker on, and frame generation
    // at 3x where it was on at 2x. The layer still asks Streamline how many frames the card gives
    // and keeps 2x if the mod did not raise that (`streamline.rs`, "more frames asked").
    let forced = s.get("OCHIN_FORCE_MFG_RTX40").map(String::as_str)
        .or_else(|| menu.iter().find(|(k, _)| k == "OCHIN_FORCE_MFG_RTX40").map(|(_, v)| v.as_str()))
        == Some("1");
    if forced {
        force_mfg(&mut s);
    }
    // Fetched once it is on, as turning it on said; loaded only where it unlocks something.
    if s.get("OCHIN_MFG_UNLOCKER").is_some_and(|v| v == "1")
        && let Some(dll) = mfg_dll()
    {
        if mfg_loaded(&s) {
            s.insert("OCHIN_MFG_UNLOCKER_DLL".to_owned(), dll.to_string_lossy().into_owned());
        } else {
            println!("MFG Unlocker is on but not loaded: this start has no DLSS frame generation (off, or");
            println!("AMD's FSR 3 picked), the one thing it unlocks. A start with it on or ready loads it.");
        }
    }
    // The first start of this ochin-nvidia.exe (no mark for its bytes yet): every shader is made
    // before the game runs (main.rs calls `preload`), so the driver has them all before the
    // title's first frame instead of making them while the world loads.
    // `--set OCHIN_WARMUP_RESTART=<seconds>`: the warm-up restart instead.
    // With or without frame generation: draws wait for their pipelines
    // (OCHIN_PIPELINE_WAIT_ALL), so a start that makes them in the world stutters (#4176).
    // A named OCHIN_CACHE_DIR (benches, tests) preloads only when its pipelines are missing.
    let restart = s.contains_key("OCHIN_WARMUP_RESTART");
    let named_cache = std::env::var_os("OCHIN_CACHE_DIR").is_some();
    // Not forced (user, 2026-11-30): only F1's PRELOAD SHADERS preloads, or
    // `--set OCHIN_FIRST_START_PRELOAD=1` for the old first-start preload.
    let first_start = s.get("OCHIN_FIRST_START_PRELOAD").is_some_and(|v| v == "1");
    let warmup_mark = if restart || named_cache || !first_start { None } else { warmup_mark(&home, &program) };
    let preload_mark = (!restart).then(|| mark_path(&home, &program)).flatten();
    if warmup_mark.is_some() {
        println!("First start of this version of ochin-nvidia.exe: preloading shaders before the game starts.");
        println!("This can take a while and is recorded once it succeeds.");
    }
    // Where the menu saves, and how it starts the title again: with this start's options.
    s.insert("OCHIN_MENU_FILE".to_owned(), menu_file.to_string_lossy().into_owned());
    set_restart(&mut s, &program, &exe, o);
    let log = log_file(&home.join("logs"))?;
    let console = if series_s { "series-s" } else { "series-x" };
    let line: Vec<String> = s.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mods_line = if mods.is_empty() {
        String::new()
    } else {
        println!("Beside this program, loaded in its place by Windows: {} (a mod, e.g. MFG Unlocker).", mods.join(", "));
        format!("# beside ochin-nvidia.exe (mods, loaded instead of Windows' own): {}\n", mods.join(" "))
    };
    let note_lines: String = no_dlss_note.lines().map(|l| format!("# {l}\n")).collect();
    for l in no_dlss_note.lines() {
        println!("{l}");
    }
    std::fs::write(&log, format!("# console={console} build=release version={} switches: {}\n{mods_line}{note_lines}", ochin_hle::start_notice::BUILD, line.join(" ")))
        .with_context(|| format!("writing {}", log.display()))?;
    println!("Log: {}", log.display());
    s.insert("OCHIN_LOG_FILE".to_owned(), log.to_string_lossy().into_owned());

    let leftover = leftovers(std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()));
    // SAFETY: the first thing this process does: no other thread of ours runs yet.
    unsafe {
        for k in leftover {
            std::env::remove_var(k);
        }
        for (k, v) in &s {
            std::env::set_var(k, v);
        }
    }
    keep_ram();
    Ok(Ready { exe, series_s, warmup_mark, preload_mark })
}

/// `OCHIN_KEEP_RAM_GB=<n>` (unset: nothing): a hard minimum of `n` GB for
/// this process's working set, so that Windows does not trim the game's
/// memory out to the page file under pressure. On a 32 GB PC the game
/// commits about 28 GB; when the PC ran low, Windows cut its working set
/// from 15 GB to 2 GB at once and the game ran at half speed for minutes
/// while it read its memory back from disk. Other programs are paged out
/// instead. Too large a number for the PC, and Windows refuses it (logged).
/// Not with `OCHIN_RAM_TRIM` (`whole` or `soft`): a hard minimum would
/// stop its hand-backs at that size (issue 4687).
fn keep_ram() {
    let Some(gb) = std::env::var("OCHIN_KEEP_RAM_GB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|gb| *gb > 0)
    else {
        return;
    };
    if std::env::var("OCHIN_RAM_TRIM").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "whole" | "soft")) {
        println!("Memory: OCHIN_KEEP_RAM_GB={gb} left off, OCHIN_RAM_TRIM hands memory back instead.");
        return;
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessWorkingSetSizeEx(process: isize, min: usize, max: usize, flags: u32) -> i32;
        fn GetLastError() -> u32;
    }
    // QUOTA_LIMITS_HARDWS_MIN_ENABLE: the minimum is kept even under
    // pressure; QUOTA_LIMITS_HARDWS_MAX_DISABLE: the maximum is only a hint.
    const FLAGS: u32 = 0x1 | 0x8;
    let min = gb << 30;
    // SAFETY: our own process's pseudo handle and plain sizes.
    let (ok, error) = unsafe {
        let ok = SetProcessWorkingSetSizeEx(GetCurrentProcess(), min, min.saturating_mul(2), FLAGS) != 0;
        (ok, if ok { 0 } else { GetLastError() })
    };
    if ok {
        println!("Memory: at least {gb} GB of the game's memory is kept in RAM (OCHIN_KEEP_RAM_GB).");
    } else {
        println!("Memory: Windows refused to keep {gb} GB in RAM (error {error}); running without it.");
    }
}

/// What a plain `darner play` puts into the environment, for `shaders`, `warm` and
/// `preload` run on their own: several of these switches are part of the shader cache
/// key, so translations and pipelines made without them are not the ones a start looks for.
/// A variable already set stays as it is, and a start's `--set` is not known here (as a
/// `preload` that `play` runs gets those through the environment it already has).
pub(crate) fn apply_defaults() {
    #[derive(clap::Parser)]
    struct Plain {
        #[command(flatten)]
        play: Play,
    }
    use clap::Parser;
    let Ok(home) = home() else { return };
    let menu = parse_menu(&std::fs::read_to_string(home.join("ochin-settings.txt")).unwrap_or_default());
    let (s, _) = settings(&Plain::parse_from(["play"]).play, &menu, None);
    // SAFETY: before anything else is set up: no other thread of ours runs yet.
    unsafe {
        for (k, v) in s.iter().filter(|(k, _)| std::env::var_os(k).is_none()) {
            std::env::set_var(k, v);
        }
    }
}

/// A PowerShell word holding `text` as it is.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The arguments the warm-up and the F1 menu's restarts start the title
/// again with (`OCHIN_MENU_ARGS`, after `& $env:OCHIN_MENU_PLAY` in PowerShell):
/// this start's own options, so those given on the command line (`--series-s`,
/// `--dlss`, `--framegen`, `--set` ...) are kept. Values saved in the F1 menu
/// still win over them, as at every start. A preload is not asked again.
fn restart_args(o: &Play) -> String {
    let mut args = vec!["play".to_owned(), "$env:OCHIN_MENU_EXE".to_owned()];
    if o.series_s {
        args.push("--series-s".to_owned());
    }
    args.extend(["--res".to_owned(), quoted(&o.res), "--dlss".to_owned(), quoted(&o.dlss)]);
    if let Some(x) = o.framegen {
        args.extend(["--framegen".to_owned(), x.to_string()]);
    }
    if o.framegen_ready && !o.no_framegen_ready {
        args.push("--framegen-ready".to_owned());
    }
    args.extend(["--fg-type".to_owned(), quoted(&o.fg_type), "--fps".to_owned(), o.fps.to_string()]);
    for more in &o.more {
        args.extend(["--set".to_owned(), quoted(more)]);
    }
    args.join(" ")
}

/// The `OCHIN_...` variables to clear: every one but the kept paths.
/// Names compare without case, as Windows reads them: a differently cased
/// leftover would survive the clearing and still answer the settings'
/// lookups.
fn leftovers(names: impl Iterator<Item = String>) -> Vec<String> {
    names.filter(|k| stale_switch(k)).collect()
}

/// Whether the console window is this start's own: no other process is in it (a double
/// click made it), or the F1 menu's restart made it (`OCHIN_MENU_PLAY` is set there, with
/// its PowerShell in the console too). Started from a console someone is typing in, it is
/// theirs. Asked before the settings clear the `OCHIN_...` variables.
pub(crate) fn console_is_ours() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut ids = [0u32; 4];
    // SAFETY: the list has the room it says.
    let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    count == 1 || std::env::var_os("OCHIN_MENU_PLAY").is_some()
}

/// The window the console is shown in: Windows Terminal's (the console's own window is
/// hidden and owned by it), or the old console's own.
fn console_window() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor};
    // SAFETY: plain queries of windows.
    unsafe {
        let console = GetConsoleWindow();
        if console.is_null() {
            return None;
        }
        let top = GetAncestor(console, GA_ROOTOWNER);
        Some(if top.is_null() { console } else { top })
    }
}

/// The console window goes to the taskbar once the game is about to start: its lines are
/// for reports, not for watching (they are all in the log file too). Only a console that is
/// this start's own (`ours`, [`console_is_ours`]); `OCHIN_SHOW_CONSOLE=1` leaves it open.
pub(crate) fn minimise_console(ours: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
    if !ours || std::env::var_os("OCHIN_SHOW_CONSOLE").is_some_and(|v| v == "1") {
        return;
    }
    if let Some(window) = console_window() {
        // SAFETY: a window handle just asked for.
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
    }
}

/// The console window back on the screen, for an error to be read.
pub(crate) fn restore_console() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, ShowWindow};
    if let Some(window) = console_window() {
        // SAFETY: a window handle just asked for.
        unsafe { ShowWindow(window, SW_RESTORE) };
    }
}

/// After a start that went wrong in a window of its own (a double click):
/// the text stays until a key is pressed.
pub(crate) fn hold_window() {
    if std::io::stdin().is_terminal() {
        print!("Press Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An older settings file loses its engine switches once (if the player says yes) and
    /// keeps every other line; a file of this version is left as it is.
    /// The update check: only a release build is told, only of a newer release, and the
    /// API's JSON is read for its tag.
    #[test]
    fn the_update_check_names_only_a_newer_release() {
        assert_eq!(release_of("v2026.12.02.01"), Some("v2026.12.02.01"));
        assert_eq!(release_of("v2026.12.02.01-3"), Some("v2026.12.02.01"));
        assert_eq!(release_of("bf4cc762"), None);
        assert_eq!(release_of("v2026.12.01.01-test"), None);
        assert_eq!(release_of("unknown"), None);
        assert_eq!(newer_release("v2026.12.02.01", "v2026.12.03.01"), Some("v2026.12.03.01"));
        assert_eq!(newer_release("v2026.12.02.01-7", "v2026.12.02.02"), Some("v2026.12.02.02"));
        assert_eq!(newer_release("v2026.12.02.01-7", "v2026.12.02.01"), None);
        assert_eq!(newer_release("v2026.12.02.01", "v2026.12.01.02"), None);
        assert_eq!(newer_release("bf4cc762", "v2026.12.03.01"), None);
        let json = r#"{"id":43032,"tag_name": "v2026.12.02.01","target_commitish":"bf4c"}"#;
        assert_eq!(tag_name(json), Some("v2026.12.02.01"));
        assert_eq!(tag_name("{}"), None);
        assert_eq!(tag_name(""), None);
    }

    /// #205: the PowerShell launcher takes play mode's defaults from `darner play-defaults`;
    /// its own table must not set any of them to something else (the menu and `-More` still can).
    #[test]
    fn the_powershell_launcher_sets_no_play_default_differently() {
        let script = include_str!("../../../scripts/play-nvidia.ps1");
        let table = &script[script.find("$settings = @{").unwrap()..];
        let table = &table[..table.find("\n}").unwrap()];
        for line in table.lines().filter(|l| !l.trim_start().starts_with('#')) {
            for part in line.split(';') {
                let Some((name, value)) = part.split_once('=') else { continue };
                let (name, value) = (name.trim(), value.trim().trim_matches('\''));
                if let Some((_, ours)) = SETTINGS.iter().find(|(n, _)| *n == name) {
                    assert_eq!(value, *ours, "scripts\\play-nvidia.ps1 sets {name}={value}, play mode {name}={ours}");
                }
            }
        }
    }

    #[test]
    fn an_older_settings_file_loses_its_engine_switches_once() {
        let old = "# Saved\r\nOCHIN_MENU_RES=1440\r\nOCHIN_ALIAS_TARGETS=0\r\nOCHIN_TEX_PARK=\r\nOCHIN_AMBIENT=0.8\r\nOCHIN_RELAY=2\r\nOCHIN_TEXTURE_QUALITY=half\r\nOCHIN_PANEL_SEE=25\r\n";
        let (new, gone) = migrated(old).unwrap();
        assert_eq!(
            new,
            "# Saved\r\nOCHIN_MENU_RES=1440\r\nOCHIN_AMBIENT=0.8\r\nOCHIN_TEXTURE_QUALITY=half\r\nOCHIN_PANEL_SEE=25\r\nOCHIN_MENU_SETTINGS_VERSION=2\r\n"
        );
        assert_eq!(gone, ["OCHIN_ALIAS_TARGETS=0", "OCHIN_TEX_PARK=", "OCHIN_RELAY=2"]);
        assert!(migrated(&new).is_none());
        // Set by hand again afterwards: the player's line stays.
        assert!(migrated(&format!("{new}OCHIN_ALIAS_TARGETS=0\r\n")).is_none());
        // A file of version 1 (the test build's question) is asked once more: the rule is wider now.
        let (again, more) = migrated("OCHIN_MENU_SETTINGS_VERSION=1\r\nOCHIN_THIN=1\r\nOCHIN_MENU_RT=off\r\n").unwrap();
        assert_eq!((again.as_str(), more), ("OCHIN_MENU_RT=off\r\nOCHIN_MENU_SETTINGS_VERSION=2\r\n", vec!["OCHIN_THIN=1".to_owned()]));
        // Nothing to take out: only the version is added.
        let (plain, none) = migrated("OCHIN_MENU_RES=1440\r\n").unwrap();
        assert_eq!((plain.as_str(), none.len()), ("OCHIN_MENU_RES=1440\r\nOCHIN_MENU_SETTINGS_VERSION=2\r\n", 0));
    }

    /// RAY TRACING goes to the card's ray tracing cores where it has them, unless the switch
    /// was given or `OCHIN_RT_HARDWARE=0`; the card is asked only when it could apply.
    #[test]
    fn ray_tracing_takes_the_cards_cores_where_it_has_them() {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
        };
        let mut s = map(&[("OCHIN_BVH_BUILDER", "1")]);
        assert!(prefer_hardware_rt(&mut s, || true));
        assert_eq!(s.get("OCHIN_HW_RT").map(String::as_str), Some("1"));

        let mut s = map(&[("OCHIN_BVH_BUILDER", "1")]);
        assert!(!prefer_hardware_rt(&mut s, || false), "a card without DXR 1.1 keeps the shaders' walk");
        assert!(!s.contains_key("OCHIN_HW_RT"));

        for given in [
            map(&[("OCHIN_BVH_BUILDER", "1"), ("OCHIN_HW_RT", "0")]),
            map(&[("OCHIN_BVH_BUILDER", "1"), ("OCHIN_RT_HARDWARE", "0")]),
            map(&[("OCHIN_BVH_BUILDER", "0")]),
            map(&[]),
        ] {
            let mut s = given.clone();
            assert!(!prefer_hardware_rt(&mut s, || panic!("the card is not asked here")));
            assert_eq!(s, given);
        }
    }

    #[test]
    fn clearing_the_shader_cache_leaves_the_translated_title() {
        let cache = std::env::temp_dir().join(format!("darner-clear-shaders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        for (file, bytes) in [("shaders/00/a.bin", 3), ("shaders/01/b.bin", 4), ("pipelines/known-pipelines.bin", 5), ("images/title.dll", 7)] {
            let path = cache.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![0u8; bytes]).unwrap();
        }
        assert_eq!(clear_shaders_in(&cache).unwrap(), 12);
        assert!(!cache.join("shaders").exists());
        assert!(!cache.join("pipelines").exists());
        assert!(cache.join("images/title.dll").is_file());
        // Again, with nothing left to clear.
        assert_eq!(clear_shaders_in(&cache).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn shaders_of_another_translator_are_deleted_once() {
        let cache = std::env::temp_dir().join(format!("darner-stale-shaders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let put = |file: &str, bytes: usize| {
            let path = cache.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![0u8; bytes]).unwrap();
        };
        // A cache from before the mark: translated shaders and compiled host
        // pipeline artifacts are deleted; the title's pipeline book and
        // translated image stay so `preload` can rebuild host pipelines.
        put("shaders/00/a.bin", 4);
        put("pipelines/host-pipelines.bin", 6);
        put("pipelines/host-pipelines.next", 2);
        put("pipelines/host-pipelines.lock", 0);
        put("pipelines/host-pipelines.tmp-1", 3);
        put("pipelines/adapters/gpu0/host-pipelines.bin", 8);
        put("pipelines/warm-done.txt", 5);
        put("pipelines/warm-bad.txt", 1);
        let book = [
            "pipelines/known-pipelines.bin",
            "pipelines/known-shaders.bin",
            "pipelines/early-pipelines.txt",
            "pipelines/slow-pipelines.txt",
            "pipelines/static-samplers.txt",
        ];
        for file in book {
            put(file, 9);
        }
        put("images/title.dll", 7);
        assert_eq!(clear_stale_in(&cache, "new 1").unwrap(), Some(29));
        assert!(!cache.join("shaders").exists());
        for gone in [
            "pipelines/host-pipelines.bin",
            "pipelines/host-pipelines.next",
            "pipelines/host-pipelines.lock",
            "pipelines/host-pipelines.tmp-1",
            "pipelines/adapters",
            "pipelines/warm-done.txt",
            "pipelines/warm-bad.txt",
        ] {
            assert!(!cache.join(gone).exists(), "{gone} should be deleted");
        }
        for kept in book {
            assert!(cache.join(kept).is_file(), "{kept} should be kept");
        }
        assert!(cache.join("images/title.dll").is_file());
        // The same translator: what it made is kept.
        put("shaders/00/b.bin", 4);
        put("pipelines/adapters/gpu0/host-pipelines.bin", 8);
        assert_eq!(clear_stale_in(&cache, "new 1").unwrap(), None);
        assert!(cache.join("shaders/00/b.bin").is_file());
        assert!(cache.join("pipelines/adapters/gpu0/host-pipelines.bin").is_file());
        // Another one: deleted again, the pipeline book still kept, and the mark names it.
        assert_eq!(clear_stale_in(&cache, "newer 1").unwrap(), Some(12));
        for kept in book {
            assert!(cache.join(kept).is_file(), "{kept} should survive a second translator change");
        }
        assert_eq!(std::fs::read_to_string(cache.join(TRANSLATOR_MARK)).unwrap(), "newer 1");
        // Only the pipeline book present (no stale artifacts): nothing deleted, mark written.
        let _ = std::fs::remove_file(cache.join(TRANSLATOR_MARK));
        assert_eq!(clear_stale_in(&cache, "newest 1").unwrap(), None);
        assert_eq!(std::fs::read_to_string(cache.join(TRANSLATOR_MARK)).unwrap(), "newest 1");
        for kept in book {
            assert!(cache.join(kept).is_file());
        }
        // No cache yet: nothing to delete, the mark is written.
        let _ = std::fs::remove_dir_all(&cache);
        assert_eq!(clear_stale_in(&cache, "new 1").unwrap(), None);
        assert!(cache.join(TRANSLATOR_MARK).is_file());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn an_unsuccessful_preload_is_retried_on_the_next_start() {
        use std::os::windows::process::ExitStatusExt;
        use std::process::ExitStatus;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("launcher");
        std::fs::write(&program, b"test launcher").unwrap();
        let mark = warmup_mark(dir.path(), &program).unwrap();
        assert!(!mark.exists());

        finish_preload(Err(std::io::ErrorKind::NotFound.into()), Some(&mark), 0.0);
        assert_eq!(warmup_mark(dir.path(), &program).as_deref(), Some(mark.as_path()));

        finish_preload(Ok(ExitStatus::from_raw(1)), Some(&mark), 0.0);
        assert_eq!(warmup_mark(dir.path(), &program).as_deref(), Some(mark.as_path()));

        finish_preload(Ok(ExitStatus::from_raw(0)), Some(&mark), 0.0);
        assert!(mark.is_file());
        assert!(warmup_mark(dir.path(), &program).is_none());
    }

    /// The default bindings are written where there is no file, and a file that is there is
    /// kept as it is, whatever it holds: also an empty one, and a folder of that name.
    #[test]
    fn the_default_bindings_are_never_written_over_a_file_that_is_there() {
        let home = std::env::temp_dir().join(format!("darner-default-bindings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("bindings.ini");
        default_bindings(&file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), MNK_BINDINGS);
        for own in ["Y = E\nSensitivity = 0.3\n", ""] {
            std::fs::write(&file, own).unwrap();
            default_bindings(&file).expect("a file already there is not an error");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), own);
        }
        // no folder to write in: an error, and nothing made
        let nowhere = home.join("gone").join("bindings.ini");
        assert!(default_bindings(&nowhere).is_err());
        assert!(!nowhere.exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    fn options() -> Play {
        Play {
            exe: None,
            series_s: false,
            res: "1440".to_owned(),
            dlss: "quality".to_owned(),
            framegen: None,
            framegen_ready: false,
            no_framegen_ready: false,
            fg_type: "auto".to_owned(),
            fps: 1000,
            more: Vec::new(),
            preload: false,
        }
    }

    /// The clearing takes every `OCHIN_...` variable however it is
    /// cased, and leaves the kept paths: Windows reads the names without
    /// case, so `darner_framegen` would answer a `OCHIN_FRAMEGEN`
    /// lookup and survive the settings.
    #[test]
    fn a_differently_cased_darner_leftover_is_cleared_too() {
        let names = [
            "ochin_framegen",
            "Ochin_Fps",
            "OCHIN_GAME_DIR",
            "OTHER_DARNER",
            "ochin_lowercase",
        ];
        let gone = leftovers(names.into_iter().map(String::from));
        assert_eq!(
            gone,
            ["ochin_framegen", "Ochin_Fps", "ochin_lowercase"]
        );
    }

    #[test]
    fn restart_arguments_keep_the_title_path_out_of_powershell_source() {
        let launcher = Path::new(r"C:\Player’s files\ochin-nvidia.exe");
        let title = Path::new(r"D:\Jeux 雪\Player's game.exe");
        let mut settings = BTreeMap::new();
        for (ready, disabled) in [(false, false), (true, false), (true, true)] {
            let o = Play {
                framegen_ready: ready,
                no_framegen_ready: disabled,
                ..options()
            };
            set_restart(&mut settings, launcher, title, &o);
            assert_eq!(Path::new(&settings["OCHIN_MENU_PLAY"]), launcher);
            assert_eq!(Path::new(&settings["OCHIN_MENU_EXE"]), title);
            assert_eq!(
                Path::new(&settings["OCHIN_MENU_CWD"]),
                std::env::current_dir().unwrap()
            );
            let args = &settings["OCHIN_MENU_ARGS"];
            assert!(args.starts_with("play $env:OCHIN_MENU_EXE "));
            assert_eq!(
                args.split_whitespace().any(|arg| arg == "--framegen-ready"),
                ready && !disabled
            );
        }
    }

    #[test]
    fn a_restart_keeps_the_options_of_the_command_line() {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct Line {
            #[command(flatten)]
            play: Play,
        }
        let first = [
            "x", "--series-s", "--dlss", "performance", "--framegen", "2", "--fg-type", "dlss", "--set", "OCHIN_MFG_UNLOCKER=1", "--set",
            "OCHIN_X=a b's", "--preload",
        ];
        let o = Line::try_parse_from(first).unwrap().play;
        let args = restart_args(&o);
        assert_eq!(
            args,
            r"play $env:OCHIN_MENU_EXE --series-s --res '1440' --dlss 'performance' --framegen 2 --fg-type 'dlss' --fps 1000 --set 'OCHIN_MFG_UNLOCKER=1' --set 'OCHIN_X=a b''s'"
        );
        // Read back as PowerShell reads it: the same options again, and no preload.
        let mut words: Vec<String> = Vec::new();
        let (mut word, mut open, mut chars) = (String::new(), false, args.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                '\'' if open && chars.peek() == Some(&'\'') => {
                    word.push('\'');
                    chars.next();
                }
                '\'' => open = !open,
                ' ' if !open => words.push(std::mem::take(&mut word)),
                _ => word.push(c),
            }
        }
        words.push(word);
        assert_eq!(words[1], "$env:OCHIN_MENU_EXE");
        let again = Line::try_parse_from(std::iter::once("x".to_owned()).chain(words.into_iter().skip(2))).unwrap().play;
        assert_eq!(restart_args(&again), args);
        assert!(o.preload && !again.preload);
        let plain = Line::try_parse_from(["x"]).unwrap().play;
        assert_eq!(
            restart_args(&plain),
            r"play $env:OCHIN_MENU_EXE --res '1440' --dlss 'quality' --fg-type 'auto' --fps 1000"
        );
    }

    #[test]
    fn the_verbatim_prefix_goes_and_a_share_keeps_its_server() {
        let plain = |p: &str| without_verbatim_prefix(Path::new(p));
        assert_eq!(
            plain(r"\\?\C:\Games\NVIDIA\game_scarlett_master.exe"),
            Path::new(r"C:\Games\NVIDIA\game_scarlett_master.exe")
        );
        // What `canonicalize` gives a title on a network share or mapped drive: still a share.
        assert_eq!(
            plain(r"\\?\UNC\nas\games\NVIDIA\game_scarlett_master.exe"),
            Path::new(r"\\nas\games\NVIDIA\game_scarlett_master.exe")
        );
        assert_eq!(
            plain(r"D:\dump\game_scarlett_master.exe"),
            Path::new(r"D:\dump\game_scarlett_master.exe")
        );
    }

    #[test]
    fn play_keeps_the_storage_paths_when_resetting_switches() {
        for name in ["OCHIN_HOME", "OCHIN_Home", "OCHIN_CACHE_DIR", "OCHIN_DATA_DIR"] {
            assert!(!stale_switch(name), "{name}");
        }
        assert!(stale_switch("OCHIN_PRELOAD"));
        assert!(stale_switch("OCHIN_LOG_FILE"));
    }

    #[test]
    fn a_plain_start_is_the_launchers() {
        let dir = Path::new(r"C:\nvidia");
        let (s, series_s) = settings(&options(), &[], Some(dir));
        assert!(!series_s);
        for (k, v) in SETTINGS {
            assert_eq!(s.get(*k).map(String::as_str), Some(*v), "{k}");
        }
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!(get("OCHIN_NATIVE_1440P"), Some("1"));
        assert_eq!((get("OCHIN_DLSS"), get("OCHIN_DLSS_MODE")), (Some("1"), Some("quality")));
        assert_eq!(get("OCHIN_STREAMLINE_DIR"), Some(r"C:\nvidia"));
        // frame generation off and not made ready: no swap chain of Streamline's, no memory held back
        assert!(!s.contains_key("OCHIN_FRAMEGEN") && !s.contains_key("OCHIN_FRAMEGEN_X"));
        assert!(!s.contains_key("OCHIN_FSR_FRAMEGEN") && !s.contains_key("OCHIN_TEXTURE_ROOM_PERCENT"));
        // ready, off, with a little memory held back for it, when asked
        let mut o = options();
        o.framegen_ready = true;
        let (s, _) = settings(&o, &[], Some(dir));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("OCHIN_FRAMEGEN"), get("OCHIN_FRAMEGEN_X")), (Some("1"), Some("0")));
        assert_eq!(get("OCHIN_TEXTURE_ROOM_PERCENT"), Some("86"));
        assert_eq!(get("OCHIN_FRAMEGEN_ROOM_RESERVE"), Some("1"));
        assert_eq!(get("OCHIN_FRAME_INTERVAL_US"), Some("1000"));
        assert_eq!((get("OCHIN_MENU_DLSS"), get("OCHIN_MENU_FRAMEGEN")), (Some("quality"), Some("0")));
        assert_eq!((get("OCHIN_MENU_CONSOLE"), get("OCHIN_MENU_FPS")), (Some("series-x"), Some("1000")));
    }

    #[test]
    fn a_book_without_made_pipelines_is_preloaded() {
        let dir = std::env::temp_dir().join(format!("darner-needs-pipelines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("adapters/gpu0")).unwrap();
        // No book: nothing to make.
        assert!(!needs_pipelines(&dir));
        std::fs::write(dir.join("known-pipelines.bin"), [1u8; 8]).unwrap();
        assert!(needs_pipelines(&dir));
        std::fs::write(dir.join("adapters/gpu0/host-pipelines.bin"), [1u8; 8]).unwrap();
        assert!(!needs_pipelines(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ultra_performance_overrides_every_row() {
        let menu = parse_menu(
            "OCHIN_MENU_CONSOLE=series-x
OCHIN_MENU_S_RES=720
OCHIN_HW_RT=1
OCHIN_AMBIENT=1
OCHIN_LEAVE_OUT=
OCHIN_MENU_ULTRA=1
",
        );
        let (s, series_s) = settings(&options(), &menu, Some(Path::new("sdk")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert!(series_s);
        assert_eq!(get("OCHIN_DLSS_MODE"), Some("performance"));
        assert_eq!(get("OCHIN_MENU_S_RES"), Some("540"));
        for k in ULTRA_OFF {
            assert!(!s.contains_key(*k), "{k} still set");
        }
        assert_eq!(get("OCHIN_LEAVE_OUT"), Some(ULTRA_LEAVE_OUT));
        assert_eq!((get("OCHIN_VRAM_BUDGET_MB"), get("OCHIN_MEMORY_CARD_MB")), (Some("6144"), Some("1536")));
        assert_eq!(get("OCHIN_MENU_ULTRA"), Some("1"));
        // Off, the rows count again.
        let (s, series_s) = settings(&options(), &parse_menu("OCHIN_MENU_ULTRA=0
"), None);
        assert!(!series_s && !s.contains_key("OCHIN_VRAM_BUDGET_MB"));
        assert_eq!(s.get("OCHIN_MENU_ULTRA").map(String::as_str), Some("0"));
    }

    #[test]
    fn presets_and_the_one_ray_tracing_row() {
        let run = |text: &str| settings(&options(), &parse_menu(text), Some(Path::new("sdk"))).0;
        let get = |s: &BTreeMap<String, String>, k: &str| s.get(k).cloned();
        // The preset row: ultra is ULTRA PERFORMANCE; a saved preset wins over an older ULTRA line.
        let s = run("OCHIN_MENU_PRESET=ultra\r\n");
        assert_eq!(get(&s, "OCHIN_VRAM_BUDGET_MB").as_deref(), Some("6144"));
        assert_eq!(get(&s, "OCHIN_MENU_PRESET").as_deref(), Some("ultra"));
        let s = run("OCHIN_MENU_ULTRA=1\r\nOCHIN_MENU_PRESET=max\r\n");
        assert_eq!((get(&s, "OCHIN_VRAM_BUDGET_MB"), get(&s, "OCHIN_MENU_PRESET").as_deref()), (None, Some("max")));
        assert_eq!(get(&run("OCHIN_MENU_ULTRA=1\r\n"), "OCHIN_MENU_PRESET").as_deref(), Some("ultra"));
        assert_eq!(get(&run(""), "OCHIN_MENU_PRESET").as_deref(), Some("custom"));
        // RAY TRACING: one of the two switches, never both, over the older lines.
        let s = run("OCHIN_HW_RT=1\r\nOCHIN_MENU_RT=software\r\n");
        assert_eq!((get(&s, "OCHIN_BVH_BUILDER").as_deref(), get(&s, "OCHIN_HW_RT")), (Some("1"), None));
        let s = run("OCHIN_BVH_BUILDER=1\r\nOCHIN_MENU_RT=hardware\r\n");
        assert_eq!((get(&s, "OCHIN_BVH_BUILDER"), get(&s, "OCHIN_HW_RT").as_deref()), (None, Some("1")));
        let s = run("OCHIN_BVH_BUILDER=1\r\nOCHIN_MENU_RT=off\r\n");
        assert_eq!((get(&s, "OCHIN_BVH_BUILDER"), get(&s, "OCHIN_HW_RT")), (None, None));
        // Not saved: an older file's line stands, and the row shows it.
        assert_eq!(get(&run("OCHIN_HW_RT=1\r\n"), "OCHIN_MENU_RT").as_deref(), Some("hardware"));
        assert_eq!(get(&run("OCHIN_BVH_BUILDER=1\r\n"), "OCHIN_MENU_RT").as_deref(), Some("software"));
        assert_eq!(get(&run(""), "OCHIN_MENU_RT").as_deref(), Some("off"));
    }

    #[test]
    fn without_nvidias_files_there_is_no_dlss() {
        let (s, _) = settings(&options(), &[], None);
        let get = |k: &str| s.get(k).map(String::as_str);
        assert!(!s.contains_key("OCHIN_DLSS") && !s.contains_key("OCHIN_FRAMEGEN"));
        assert_eq!(get("OCHIN_MENU_DLSS"), Some("off"));
        // nor FSR 3 frame generation, off and not made ready
        assert!(!s.contains_key("OCHIN_FSR_FRAMEGEN") && !s.contains_key("OCHIN_FRAMEGEN_X"));
        assert!(!s.contains_key("OCHIN_TEXTURE_ROOM_PERCENT"));
        assert_eq!(get("OCHIN_MENU_FG_TYPE"), Some("auto"));
        // nor when asked: made ready without DLSS, the title's own FidelityFX check stopped the
        // game (#331, #459)
        let mut o = options();
        o.framegen_ready = true;
        let (s, _) = settings(&o, &[], None);
        assert!(!s.contains_key("OCHIN_FSR_FRAMEGEN") && !s.contains_key("OCHIN_FRAMEGEN_X"));
    }

    #[test]
    fn saved_dlss_is_shown_even_when_the_download_failed() {
        let mut o = options();
        o.dlss = "off".into();
        let menu = parse_menu("OCHIN_MENU_DLSS=quality\r\nOCHIN_MENU_DLSS=balanced\r\n");
        let (missing, _) = settings(&o, &menu, None);
        assert_eq!(missing["OCHIN_MENU_DLSS"], "balanced");
        assert!(!missing.contains_key("OCHIN_DLSS"));
        assert!(!missing.contains_key("OCHIN_DLSS_MODE"));
        let (installed, _) = settings(&o, &menu, Some(Path::new("sdk")));
        assert_eq!(installed["OCHIN_DLSS_MODE"], "balanced");
        assert_eq!(installed["OCHIN_DLSS"], "1");
    }

    #[test]
    fn experimental_fsr4_uses_pc_upscaling_without_streamline() {
        let mut options = options();
        options.fg_type = "fsr4".to_owned();
        options.framegen = Some(2);
        let (settings, _) = settings(&options, &[], None);
        assert_eq!(settings["OCHIN_PC_FSR"], "1");
        assert_eq!(settings["OCHIN_FSR_FRAMEGEN"], "4");
        assert_eq!(settings["OCHIN_DLSS_MODE"], "quality");
        assert_eq!(settings["OCHIN_MENU_FRAMEGEN"], "2");
        assert!(!settings.contains_key("OCHIN_DLSS"));
        assert!(!settings.contains_key("OCHIN_FRAMEGEN"));
    }

    #[test]
    fn what_dlss_off_turns_off_is_said() {
        let note = |o: &Play, menu: &str, dir: Option<&Path>| settings(o, &parse_menu(menu), dir).0.remove(NO_DLSS_NOTE);
        let mut o = options();
        assert_eq!(note(&o, "", None), None);
        (o.series_s, o.framegen, o.dlss) = (true, Some(2), "performance".to_owned());
        let said = note(&o, "", None).unwrap();
        assert!(said.contains("FRAME GEN OFF") && said.contains("SERIES S PICTURE"), "{said}");
        assert_eq!(note(&o, "", Some(Path::new("x"))), None);
        // DLSS off chosen, at the game's own 720: only frame generation is lost
        let said = note(&o, "OCHIN_MENU_DLSS=off\r\nOCHIN_MENU_S_RES=720\r\n", Some(Path::new("x"))).unwrap();
        assert!(said.contains("FRAME GEN OFF") && !said.contains("SERIES S PICTURE"), "{said}");
    }

    #[test]
    fn fsr_chosen_leaves_dlss_frame_generation_unasked() {
        let mut o = options();
        o.framegen = Some(3);
        let menu = parse_menu("OCHIN_MENU_FG_TYPE=fsr\r\n");
        let (s, _) = settings(&o, &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("OCHIN_DLSS"), get("OCHIN_FRAMEGEN")), (Some("1"), None));
        assert_eq!((get("OCHIN_FSR_FRAMEGEN"), get("OCHIN_FRAMEGEN_X")), (Some("1"), Some("3")));
        assert_eq!((get("OCHIN_MENU_FG_TYPE"), get("OCHIN_MENU_FRAMEGEN")), (Some("fsr"), Some("3")));
        // dlss: no FSR 3
        o.fg_type = "dlss".to_owned();
        let (s, _) = settings(&o, &[], Some(Path::new("x")));
        assert_eq!((s.get("OCHIN_FRAMEGEN").map(String::as_str), s.get("OCHIN_FSR_FRAMEGEN")), (Some("1"), None));
    }

    #[test]
    fn dlaa_does_not_enable_fsr_frame_generation() {
        // DLAA runs at native resolution (scale 1.0), not upscaling; FSR 3 frame generation
        // crashes without DLSS upscaling (0x80000003 at +0x2219650, #663).
        let mut o = options();
        o.dlss = "dlaa".to_owned();
        o.framegen = Some(3);
        let (s, _) = settings(&o, &[], Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!(get("OCHIN_DLSS"), Some("1"));
        assert_eq!(get("OCHIN_DLSS_MODE"), Some("dlaa"));
        // FSR 3 must not be set: DLAA is not upscaling
        assert!(!s.contains_key("OCHIN_FSR_FRAMEGEN"));
        // DLSS frame generation itself is fine with DLAA
        assert_eq!(get("OCHIN_FRAMEGEN"), Some("1"));
    }

    #[test]
    fn what_the_menu_saved_goes_over_the_options() {
        let menu = parse_menu(
            "# Saved by the F1 menu\r\nOCHIN_MENU_FRAMEGEN=6\r\nOCHIN_MENU_CONSOLE=series-s\r\n\
             OCHIN_MENU_DLSS=performance\r\nOCHIN_MENU_FPS=60\r\nOCHIN_BVH_BUILDER=\r\n\
             OCHIN_AMBIENT=0.5\r\nOCHIN_EARLY_DEPTH=\r\nnot a setting=1\r\n",
        );
        let (s, series_s) = settings(&options(), &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert!(series_s);
        // the Series S profile has no picture size of its own
        assert_eq!(get("OCHIN_NATIVE_1440P"), None);
        assert_eq!((get("OCHIN_DLSS_MODE"), get("OCHIN_FRAMEGEN_X")), (Some("performance"), Some("6")));
        assert_eq!(get("OCHIN_TEXTURE_ROOM_PERCENT"), Some("80"));
        assert_eq!(get("OCHIN_FRAME_INTERVAL_US"), Some("16667"));
        // a switch with a value is set, an empty one unset; the menu's own choices are not switches
        assert_eq!((get("OCHIN_AMBIENT"), get("OCHIN_EARLY_DEPTH")), (Some("0.5"), None));
        assert_eq!(get("OCHIN_BVH_BUILDER"), None);
        assert_eq!(get("OCHIN_MENU_FRAMEGEN"), Some("6"));
    }

    #[test]
    fn the_series_s_picture_sets_the_scene() {
        let get = |s: &BTreeMap<String, String>, k: &str| s.get(k).cloned();
        let s_menu = |more: &str| parse_menu(&format!("OCHIN_MENU_CONSOLE=series-s\r\n{more}"));
        // not saved yet: the DLSS mode's size, and the mode as it was
        let (s, _) = settings(&options(), &s_menu("OCHIN_MENU_DLSS=balanced\r\n"), Some(Path::new("x")));
        assert_eq!(get(&s, "OCHIN_MENU_S_RES").as_deref(), Some("626"));
        assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("balanced"));
        // 540 with DLSS: its performance mode, whatever the DLSS line held
        let (s, _) = settings(&options(), &s_menu("OCHIN_MENU_DLSS=quality\r\nOCHIN_MENU_S_RES=540\r\n"), Some(Path::new("x")));
        assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("performance"));
        assert_eq!(get(&s, "OCHIN_MENU_DLSS").as_deref(), Some("performance"));
        assert_eq!(get(&s, "OCHIN_FSR_PATH"), None);
        // 360 with DLSS: ultra performance
        let (s, _) = settings(&options(), &s_menu("OCHIN_MENU_DLSS=quality
OCHIN_MENU_S_RES=360
"), Some(Path::new("x")));
        assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("ultraperformance"));
        assert_eq!(get(&s, "OCHIN_MENU_S_RES").as_deref(), Some("360"));
        // no DLAA on Series S (its game stops at that scene size): 720 at quality, from the
        // DLSS line, a 1080 saved before, or --dlss dlaa
        for more in ["OCHIN_MENU_DLSS=dlaa\r\n", "OCHIN_MENU_DLSS=dlaa\r\nOCHIN_MENU_S_RES=1080\r\n"] {
            let (s, _) = settings(&options(), &s_menu(more), Some(Path::new("x")));
            assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("quality"), "{more}");
            assert_eq!((get(&s, "OCHIN_MENU_S_RES").as_deref(), get(&s, "OCHIN_MENU_DLSS").as_deref()), (Some("720"), Some("quality")));
        }
        let mut o = options();
        (o.series_s, o.dlss) = (true, "dlaa".to_owned());
        let (s, series_s) = settings(&o, &[], Some(Path::new("x")));
        assert!(series_s);
        assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("quality"));
        // Series X keeps it
        let (s, _) = settings(&options(), &parse_menu("OCHIN_MENU_DLSS=dlaa\r\n"), Some(Path::new("x")));
        assert_eq!(get(&s, "OCHIN_DLSS_MODE").as_deref(), Some("dlaa"));
        // without DLSS (off, or no NVIDIA files): the game's 720, never the title's FidelityFX path
        for (more, dir) in [("OCHIN_MENU_DLSS=off\r\nOCHIN_MENU_S_RES=540\r\n", Some(Path::new("x"))), ("OCHIN_MENU_S_RES=540\r\n", None)] {
            let (s, _) = settings(&options(), &s_menu(more), dir);
            assert_eq!((get(&s, "OCHIN_DLSS"), get(&s, "OCHIN_FSR_PATH"), get(&s, "OCHIN_DLSS_MODE")), (None, None, None));
            assert_eq!(get(&s, "OCHIN_MENU_S_RES").as_deref(), Some("720"));
        }
        // 720 without DLSS: the game as it is
        let (s, _) = settings(&options(), &s_menu("OCHIN_MENU_DLSS=off\r\nOCHIN_MENU_S_RES=720\r\n"), None);
        assert_eq!((get(&s, "OCHIN_FSR_PATH"), get(&s, "OCHIN_DLSS_MODE")), (None, None));
        // Series X: the Series S size changes nothing
        let (s, series_s) = settings(&options(), &parse_menu("OCHIN_MENU_S_RES=540\r\n"), Some(Path::new("x")));
        assert!(!series_s);
        assert_eq!((get(&s, "OCHIN_DLSS_MODE").as_deref(), get(&s, "OCHIN_FSR_PATH")), (Some("quality"), None));
    }

    #[test]
    fn options_and_set_are_applied() {
        let mut o = options();
        (o.res, o.dlss, o.framegen, o.fps) = ("1080to1440".to_owned(), "off".to_owned(), Some(4), 30);
        o.more = vec!["OCHIN_AMBIENT=0".to_owned(), "OCHIN_NEW = 2".to_owned()];
        let (s, _) = settings(&o, &[], Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("OCHIN_RENDER_1080P"), get("OCHIN_NATIVE_1440P")), (Some("1"), None));
        // no DLSS, so no frame generation either
        assert_eq!((get("OCHIN_DLSS"), get("OCHIN_FRAMEGEN")), (None, None));
        assert_eq!(get("OCHIN_FRAME_INTERVAL_US"), Some("33333"));
        assert_eq!((get("OCHIN_AMBIENT"), get("OCHIN_NEW")), (Some("0"), Some("2")));
    }

    #[test]
    fn an_explicit_texture_room_limit_is_not_marked_as_a_frame_generation_reserve() {
        let mut o = options();
        o.more = vec!["VICTORY_TEXTURE_ROOM_PERCENT=92".to_owned()];
        let (s, _) = settings(&o, &[], Some(Path::new(r"C:\nvidia")));
        assert_eq!(s.get("OCHIN_TEXTURE_ROOM_PERCENT").map(String::as_str), Some("92"));
        assert!(!s.contains_key("OCHIN_FRAMEGEN_ROOM_RESERVE"));
    }

    /// AMD's files are offered only to cards without DLSS Frame Generation (or FSR 3 chosen).
    #[test]
    fn cards_with_dlss_frame_generation() {
        use ochin_hle::streamline::dlss_framegen_card as fg;
        assert!(fg("NVIDIA GeForce RTX 5070") && fg("NVIDIA GeForce RTX 4070 SUPER") && fg("NVIDIA GeForce RTX 5090 Laptop GPU"));
        assert!(!fg("NVIDIA GeForce RTX 3080 Ti") && !fg("NVIDIA GeForce RTX 2060") && !fg("NVIDIA GeForce GTX 1080"));
        assert!(!fg("AMD Radeon RX 7900 XTX") && !fg("Intel(R) Arc(TM) A770 Graphics") && !fg(""));
        // Workstation cards: the name says the generation, not the number (#312).
        assert!(fg("NVIDIA RTX PRO 4000 Blackwell SFF Edition") && fg("NVIDIA RTX PRO 6000 Blackwell Workstation Edition"));
        assert!(fg("NVIDIA RTX 2000 Ada Generation") && fg("NVIDIA RTX 6000 Ada Generation") && fg("NVIDIA RTX 3500 Ada Generation Laptop GPU"));
        assert!(!fg("Quadro RTX 5000") && !fg("NVIDIA Quadro RTX 4000") && !fg("NVIDIA RTX A4500") && !fg("NVIDIA RTX A500 Laptop GPU"));
    }

    #[test]
    fn rtx_generations_from_names() {
        use ochin_hle::streamline::rtx_generation as rg;
        assert_eq!(rg("NVIDIA GeForce RTX 3070"), Some((30, false)));
        assert_eq!(rg("NVIDIA GeForce RTX 5090 Laptop GPU"), Some((50, false)));
        assert_eq!(rg("NVIDIA RTX PRO 4000 Blackwell SFF Edition"), Some((50, true)));
        assert_eq!(rg("NVIDIA RTX 2000E Ada Generation"), Some((40, true)));
        assert_eq!(rg("NVIDIA RTX A2000 12GB"), Some((30, true)));
        assert_eq!(rg("Quadro RTX 8000"), Some((20, true)));
        assert_eq!((rg("NVIDIA GeForce GTX 1080"), rg("AMD Radeon RX 7900 XTX"), rg("")), (None, None, None));
    }

    /// With Microsoft's runtime in place and still below 6.6, Windows 10 is told its floor for
    /// that runtime, not only the driver.
    #[test]
    fn the_runtime_in_place_advice_names_windows_10s_floor() {
        // Windows 10: its version is as likely as the driver (#1035).
        let ten = runtime_in_place_advice(Some(17763));
        assert!(ten.contains("build 17763") && ten.contains("1909") && ten.contains("18363.1350"), "{ten}");
        assert!(ten.contains("update Windows") && ten.contains("graphics driver"), "{ten}");
        // Windows 11, or the build unknown: the driver, as before.
        for build in [Some(22631), None] {
            let other = runtime_in_place_advice(build);
            assert!(other.contains("so it is the graphics driver") && !other.contains("1909"), "{other}");
        }
    }

    /// MFG Unlocker is offered only to RTX 20 and 30 cards.
    #[test]
    fn cards_offered_mfg_unlocker() {
        assert!(older_rtx("NVIDIA GeForce RTX 3080 Ti") && older_rtx("NVIDIA GeForce RTX 2060 SUPER") && older_rtx("NVIDIA GeForce RTX 3050 Laptop GPU"));
        assert!(!older_rtx("NVIDIA GeForce RTX 5070") && !older_rtx("NVIDIA GeForce RTX 4090") && !older_rtx("NVIDIA GeForce GTX 1080"));
        assert!(!older_rtx("NVIDIA RTX A2000") && !older_rtx("AMD Radeon RX 7900 XTX") && !older_rtx(""));
        assert!(!older_rtx("NVIDIA RTX 2000 Ada Generation") && !older_rtx("NVIDIA RTX 3500 Ada Generation Laptop GPU"));
        assert!(!older_rtx("NVIDIA RTX PRO 2000 Blackwell") && !older_rtx("Quadro RTX 5000"));
        // A mark in the name (#1028).
        assert!(older_rtx("NVIDIA GeForce RTX\u{2122} 3080") && !older_rtx("NVIDIA GeForce RTX\u{2122} 5080"));
        // Ada workstation cards numbered 2000 and 3000 have DLSS Frame Generation of their own.
        assert!(!older_rtx("NVIDIA RTX 2000 Ada Generation") && !older_rtx("NVIDIA RTX 3000 Ada Generation Laptop GPU"));
    }

    /// `darner shader-model`'s answer is read as the model and the card asked, so that a
    /// refusal names the card it measured (#1035); an answer without a card line still reads.
    #[test]
    fn the_shader_model_answer_names_its_card() {
        let answer = "card NVIDIA GeForce RTX 5070 Ti\r\nruntime C:\\WINDOWS\\SYSTEM32\\D3D12Core.dll\r\n6.8\r\n";
        assert_eq!(read_shader_model(answer), Some(((6, 8), Some("NVIDIA GeForce RTX 5070 Ti".to_owned()))));
        let older = "runtime C:\\Games\\D3D12\\D3D12Core.dll\r\n6.5\r\n";
        assert_eq!(read_shader_model(older), Some(((6, 5), None)));
        // no model: no answer, whatever else was printed
        let none = "card Intel(R) UHD Graphics 630\r\nruntime C:\\WINDOWS\\SYSTEM32\\D3D12Core.dll\r\nnone\r\n";
        assert_eq!(read_shader_model(none), None);
        assert_eq!(read_shader_model(""), None);
    }

    /// MFG Unlocker on is loaded only in a start with DLSS frame generation on or ready, the one
    /// thing it unlocks: not with it off, as in #955's run, nor with FSR 3 picked.
    #[test]
    fn mfg_unlocker_is_loaded_only_with_dlss_frame_generation() {
        let dir = Path::new(r"C:\nvidia");
        let on = parse_menu("OCHIN_MFG_UNLOCKER=1\r\n");
        let loaded = |o: &Play, menu: &[(String, String)]| mfg_loaded(&settings(o, menu, Some(dir)).0);
        let mut o = options();
        // frame generation off and not made ready, the default
        assert!(!loaded(&o, &on));
        o.framegen = Some(2);
        assert!(loaded(&o, &on));
        assert!(!loaded(&o, &parse_menu("OCHIN_MFG_UNLOCKER=1\r\nOCHIN_MENU_FG_TYPE=fsr\r\n")));
        // the option off: never asked, or turned off in the menu
        assert!(!loaded(&o, &[]));
        assert!(!loaded(&o, &parse_menu("OCHIN_MFG_UNLOCKER=1\r\nOCHIN_MFG_UNLOCKER=\r\n")));
        // ready but off: the F1 menu switches it on while playing, so the mod is there for it
        o.framegen = None;
        o.framegen_ready = true;
        assert!(loaded(&o, &on));
        // without NVIDIA's files there is no DLSS, nor its frame generation
        assert!(!mfg_loaded(&settings(&o, &on, None).0));
    }

    /// Settings read again after `prepare` clears the others survive it.
    #[test]
    fn paths_and_the_named_card_are_kept() {
        for k in [
            "OCHIN_HOME",
            "OCHIN_ADAPTER",
            "OCHIN_CACHE_DIR",
            "OCHIN_DATA_DIR",
            "OCHIN_WHEEL_SCROLL_INVERT",
            "OCHIN_MAP_DRAG_SENS",
            "OCHIN_MAP_DRAG_INVERT",
            "OCHIN_MENU_MOUSE",
            "OCHIN_VEHICLE_AUTO_CENTER",
        ] {
            assert!(KEPT.contains(&k), "{k}");
        }
    }

    #[test]
    fn controller_menu_mode_survives_startup_cleanup() {
        assert!(KEPT.contains(&"OCHIN_MENU_PAD"));
        assert!(!KEPT.contains(&"OCHIN_MENU_ARGS"));
    }

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_795_753_200), "20261127-042000");
        assert_eq!(stamp(951_782_400), "20000229-000000");
    }

    /// The page files' most, as Windows keeps them; a size Windows manages is none.
    #[test]
    fn page_files_as_windows_keeps_them() {
        let files = |f: &[&str]| f.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(page_files_most_mb(&[]), Some(0), "no page file");
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys 16384 32768"])), Some(32768));
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys 1024 2048", r"D:\page files\pagefile.sys 4096 8192"])), Some(10240));
        // Managed by Windows: on every drive, for a drive, or "System managed size".
        assert_eq!(page_files_most_mb(&files(&[r"?:\pagefile.sys"])), None);
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys"])), None);
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys 0 0"])), None);
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys 1024 2048", r"D:\pagefile.sys 0 0"])), None);
        // Not read: no warning.
        assert_eq!(page_files_most_mb(&files(&[r"C:\pagefile.sys some 2048"])), None);
    }

    /// The warning before a start: RAM and page file under 52 GB, a size Windows manages never.
    #[test]
    fn memory_warned_under_52_gb() {
        const GB: u64 = 1 << 30;
        let files = |f: &[&str]| f.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let warning = memory_warning(32 * GB, &files(&[r"C:\pagefile.sys 4096 8192"])).expect("40 GB in all");
        assert!(warning.contains("at most 40 GB") && warning.contains("32 GB of RAM and a page file of at most 8 GB"), "{warning}");
        assert!(warning.contains("at least 20480 MB"), "{warning}");
        assert!(memory_warning(16 * GB, &[]).expect("16 GB in all").contains("no page file"));
        assert_eq!(memory_warning(32 * GB, &files(&[r"C:\pagefile.sys 16384 20480"])), None, "52 GB");
        assert_eq!(memory_warning(64 * GB, &[]), None);
        assert_eq!(memory_warning(16 * GB, &files(&[r"?:\pagefile.sys"])), None);
    }
}
