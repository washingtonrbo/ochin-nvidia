//! The title's level-of-detail, culling and RAGE 9 quality settings, overridden
//! at load (`OCHIN_LOD_SCALE`, `OCHIN_SMALL_CULL`,
//! `OCHIN_VEHICLE_LOD_BIAS`, `OCHIN_LOW_SHADOWS`, `OCHIN_SHADOW_CASCADES`,
//! `OCHIN_SHADOW_DIST`, `OCHIN_LOW_VOLUMETRIC`, `OCHIN_TREE_TESS`,
//! `OCHIN_WORLD_DIST_SCALE`; each off without it): fewer and cheaper draws
//! for the submitting thread.
//!
//! The first three read their values from the title's own settings
//! (`settings.xml` in its storage, `advancedGraphics`: `lodScale`,
//! `smallCullThreshold`, `vehicleLodBias`), and the same values can be set
//! there with no code at all
//! (with the title closed). These switches do it without touching the
//! title's files, for A/B runs and launch scripts: the places in
//! `CSettingsManager::ApplySettings` (+0x22434a0, game_scarlett_master.exe
//! 1.0.2.1, the function `crate::resolution` changes the output size in)
//! that copy each value from the live settings into the global the engine
//! reads are made to store the value asked for instead. Each place is
//! compared byte for byte first and left alone, said so, if it differs.
//!
//! The title does not leave the scale there: something stores 1.0 into it
//! later (its LOD start-up, +0x1df5040, does; seen once, some 40 s into a
//! run), while the distance made of it stays. So [`apply_asked`] also keeps
//! the globals at what was asked for the rest of the run ([`hold`]).
//!
//! What the picture loses: `lodScale` sets the distance to which the
//! detailed models are drawn, `clamp(lodScale, 0, 1) * 950 + 50` metres
//! (1.0 is 1,000 m; 0.35 is 382 m), so lower-detail models and their pop
//! come nearer. `smallCullThreshold` (1.0 as the title ships) culls small
//! objects sooner the higher it is. `vehicleLodBias` (0.0) picks lower
//! vehicle models the higher it is.
//!
//! The RAGE 9 switches are a port of closed #113 (lobomfz/VIctory-xmem
//! PR #211; sites credited there to ToLIManl/VIctory-Hydra, "Stage 14", and community reverse-engineering), verified against game_scarlett_master.exe
//! 1.0.2.1. Each is one opt-in switch and leaves the title's own value when
//! it is unset:
//!
//! - `OCHIN_LOW_SHADOWS=512|768|1024|1280|1536|2048`: pins the sun's shadow
//!   map to that resolution whatever `directionalShadowQuality` is;
//! - `OCHIN_SHADOW_CASCADES=1|2|3`: caps the cascades the sun's shadow is
//!   drawn in (`4` is the title's);
//! - `OCHIN_SHADOW_DIST=low`: both shadow distances at 0 (the title reads
//!   them from its settings: extended `[rsi+0x1c4]`, 4-cascade `[rsi+0xbc]`);
//! - `OCHIN_LOW_VOLUMETRIC=1`: the volumetric/reflection map at 128 px and
//!   7 mips whatever `volumetricsQuality` is;
//! - `OCHIN_TREE_TESS=1`: tree tessellation off (the title's `on`);
//! - `OCHIN_WORLD_DIST_SCALE=0.05..=1.0`: scales the squared world
//!   LOD0/LOD1/LOD2 distances (`1.0` is the title's own and is allowed).
//!
//! `OCHIN_TITLE_QUALITY` (the title's own quality enums,
//! `title_quality`) stays the way to change the levels; these
//! switches are the force-value sites that settings cannot reach. Where a
//! switch overlaps a level (`LOW_SHADOWS` with `directionalShadowQuality`,
//! `LOW_VOLUMETRIC` with `volumetricsQuality`), the patched site wins: it
//! replaces the read or the table the level feeds. Both are logged, so the
//! run's log says which was in effect. Each applied field has one `detail:`
//! line, with the value the title had and the one asked for.

use crate::frame_rate::Patched;

/// One instruction site in the title image, verified byte-for-byte before patching.
#[derive(Clone, Copy)]
pub(crate) struct Site {
    pub(crate) at: usize,
    pub(crate) what: &'static str,
    pub(crate) bytes: &'static [u8],
}

/// Verifies `site.bytes` at `base + site.at` and writes `code` in place.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
unsafe fn write_site(base: usize, size: usize, site: &Site, code: &[u8]) -> Patched {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    if code.len() > site.bytes.len()
        || site.at.checked_add(site.bytes.len()).is_none_or(|end| end > size)
    {
        return Patched::Failed("outside the image");
    }
    let at = (base + site.at) as *mut u8;
    // SAFETY: caller guarantees readability and stable mappings.
    let current = unsafe { std::slice::from_raw_parts(at.cast_const(), site.bytes.len()) };
    if current != site.bytes {
        return Patched::Differs;
    }
    let mut old = 0u32;
    // SAFETY: `at..at+code.len()` is inside the mapped image.
    if unsafe { VirtualProtect(at.cast(), code.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Patched::Failed("VirtualProtect failed");
    }
    // SAFETY: writable and non-overlapping.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at, code.len()) };
    let mut _restored = 0u32;
    unsafe {
        VirtualProtect(at.cast(), code.len(), old, &mut _restored);
        FlushInstructionCache(GetCurrentProcess(), at.cast_const().cast(), code.len());
    }
    Patched::Done
}

/// The global the engine reads the world LOD scale from; written by
/// [`LOD_SCALE`], then turned into a distance (`clamp(s, 0, 1) * 950 + 50`
/// into +0x6b520b0) by the call that follows it (+0x5edebc0), from `xmm0`.
pub(crate) const LOD_SCALE_GLOBAL: usize = 0xa15e200;
/// The distance detailed models reach, in metres, made of it ([`LOD_SCALE`]).
pub(crate) const LOD_METRES_GLOBAL: usize = 0x6b520b0;
/// The small-object cull threshold's global ([`SMALL_CULL`]).
pub(crate) const SMALL_CULL_GLOBAL: usize = 0x684984c;
/// The vehicle LOD bias's global, stored by its setter +0x5eef340 (`vmovss
/// [+0x8fe0850], xmm0; ret`), which [`VEHICLE_LOD_BIAS`] calls.
pub(crate) const VEHICLE_LOD_BIAS_GLOBAL: usize = 0x8fe0850;
#[cfg(test)]
pub(crate) const VEHICLE_LOD_BIAS_SETTER: usize = 0x5eef340;

/// +0x224360a: `vmovss xmm0, [rsi+0xd4]` (the settings' `lodScale`) ;
/// `vmovss [+0xa15e200], xmm0`.
pub(crate) const LOD_SCALE: Site = Site {
    at: 0x224360a,
    what: "world LOD scale",
    bytes: &[
        0xc5, 0xfa, 0x10, 0x86, 0xd4, 0x00, 0x00, 0x00, // vmovss xmm0, [rsi+0xd4]
        0xc5, 0xfa, 0x11, 0x05, 0xe6, 0xab, 0xf1, 0x07, // vmovss [rip+0x7f1abe6], xmm0
    ],
};

/// +0x2243651: `vmovss xmm0, [rsi+0x10c]` (`smallCullThreshold`) ;
/// `vmovss [+0x684984c], xmm0`.
pub(crate) const SMALL_CULL: Site = Site {
    at: 0x2243651,
    what: "small-object cull threshold",
    bytes: &[
        0xc5, 0xfa, 0x10, 0x86, 0x0c, 0x01, 0x00, 0x00, // vmovss xmm0, [rsi+0x10c]
        0xc5, 0xfa, 0x11, 0x05, 0xeb, 0x61, 0x60, 0x04, // vmovss [rip+0x46061eb], xmm0
    ],
};

/// +0x2243720: `vmovss xmm0, [rsi+0x184]` (`vehicleLodBias`) ; `call
/// +0x5eef340`.
pub(crate) const VEHICLE_LOD_BIAS: Site = Site {
    at: 0x2243720,
    what: "vehicle LOD bias",
    bytes: &[
        0xc5, 0xfa, 0x10, 0x86, 0x84, 0x01, 0x00, 0x00, // vmovss xmm0, [rsi+0x184]
        0xe8, 0x13, 0xbc, 0xca, 0x03, // call +0x5eef340
    ],
};

/// +0x1ce8bb0: `GetShadowMapResolution`: `mov esi, 400h` (1024, what the
/// title hands on when the quality is not one its table has), then
/// `cmp edx, 3 ; ja` past `lea r10, [table] ; mov esi, [r10 + rax*4]` (the
/// table is `directionalShadowQuality` 0..3 = 1536, 1280, 2048, 4096 a
/// cascade).
pub(crate) const SHADOW_RES: Site = Site {
    at: 0x1ce8bb0,
    what: "shadow map resolution",
    bytes: &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, // push rsi ; push rdi ; push rbx ; sub rsp, 20h
        0xbe, 0x00, 0x04, 0x00, 0x00, // mov esi, 400h
        0x83, 0xfa, 0x03, // cmp edx, 3
        0x77, 0x0d, // ja +0x0d
        0x89, 0xd0, // mov eax, edx
        0x4c, 0x8d, 0x15, 0x2e, 0x64, 0x6f, 0x04, // lea r10, [rip+0x46f642e]
        0x41, 0x8b, 0x34, 0x82, // mov esi, [r10+rax*4]
        0x48, 0x8b, 0x7c, 0x24, 0x60, // mov rdi, [rsp+60h]
    ],
};

/// +0x5705b63: `mov dword [rip+0x2dd72cb], 4` (the shadow cascades the sun
/// draws).
pub(crate) const SHADOW_CASCADE_COUNT: Site = Site {
    at: 0x5705b63,
    what: "shadow cascade count",
    bytes: &[0xc7, 0x05, 0xcb, 0x72, 0xdd, 0x02, 0x04, 0x00, 0x00, 0x00],
};

/// +0x5ad09fd: `vmovss xmm0, [rsi+0x1c4]` (the extended shadow distance).
pub(crate) const SHADOW_DIST_EXT: Site = Site {
    at: 0x5ad09fd,
    what: "extended shadow distance",
    bytes: &[0xc5, 0xfa, 0x10, 0x86, 0xc4, 0x01, 0x00, 0x00],
};

/// +0x5ad0a66: `vmovss xmm0, [rsi+0xbc]` (the 4-cascade shadow distance).
pub(crate) const SHADOW_DIST_CASCADES: Site = Site {
    at: 0x5ad0a66,
    what: "4-cascade shadow distance",
    bytes: &[0xc5, 0xfa, 0x10, 0x86, 0xbc, 0x00, 0x00, 0x00],
};

/// +0x1c9bea0: the volumetric/reflection map resolution setter: `xor eax,
/// eax ; test ecx, ecx ; mov ecx, 80h`, the quality flag `setg al`, `shlx
/// ecx, ecx, eax` (128 px, doubled when the quality is above 0), then the
/// stores and `add eax, 7` (7 or 8 mips).
pub(crate) const VOLUMETRIC_RES: Site = Site {
    at: 0x1c9bea0,
    what: "volumetric/reflection map resolution",
    bytes: &[
        0x31, 0xc0, 0x85, 0xc9, 0xb9, 0x80, 0x00, 0x00, 0x00, // xor eax, eax ; test ecx, ecx ; mov ecx, 80h
        0xc6, 0x05, 0xc4, 0x8b, 0x8b, 0x06, 0x01, // mov byte [rip+0x68b8bc4], 1
        0x0f, 0x9f, 0xc0, // setg al
        0xc4, 0xe2, 0x79, 0xf7, 0xc9, // shlx ecx, ecx, eax
        0x89, 0x05, 0x82, 0x57, 0x8b, 0x06, // mov [rip+0x68b5782], eax
        0x83, 0xc0, 0x07, // add eax, 7
        0x89, 0x0d, 0x61, 0x57, 0x8b, 0x06, // mov [rip+0x68b5761], ecx
        0x89, 0x05, 0x5f, 0x57, 0x8b, 0x06, // mov [rip+0x68b575f], eax
        0xc3, // ret
    ],
};

/// +0x22436e9: `mov cl, [rsi+0x17c]` (`treeTessellationEnabled`) ; `call`.
pub(crate) const TREE_TESS_CALL: Site = Site {
    at: 0x22436e9,
    what: "tree tessellation",
    bytes: &[
        0x8a, 0x8e, 0x7c, 0x01, 0x00, 0x00, // mov cl, [rsi+17ch]
        0xe8, 0x8c, 0x82, 0xc7, 0x03, // call +0x3c7828c
    ],
};

/// The table the squared world LOD0/LOD1/LOD2 distances are read from (three
/// f32 there; the replacement's 16-byte operands read the fourth along with
/// them and never use it).
const WORLD_LOD_TABLE_RVA: usize = 0x7453e24;

/// +0x4fd06cb: the three squared world LOD distances: each read from
/// [`WORLD_LOD_TABLE_RVA`], squared, multiplied by the input in `xmm0` and
/// stored to `[rax]`, `[rax+4]`, `[rax+8]`. The title's code there reads
/// `xmm0` and writes only `xmm1` and `rax`; [`world_dist_scale_code`] keeps
/// it that way.
pub(crate) const WORLD_LOD_DIST_SCALE: Site = Site {
    at: 0x4fd06cb,
    what: "world LOD distance scale",
    bytes: &[
        0xc5, 0xfa, 0x10, 0x0d, 0x51, 0x37, 0x48, 0x02, // vmovss xmm1, [rip+0x2483751]
        0x48, 0x8b, 0x07, // mov rax, [rdi]
        0xc5, 0xf2, 0x59, 0xc9, // vmulss xmm1, xmm1, xmm1
        0xc5, 0xf2, 0x59, 0xc8, // vmulss xmm1, xmm1, xmm0
        0xc5, 0xfa, 0x11, 0x08, // vmovss [rax], xmm1
        0xc5, 0xfa, 0x10, 0x0d, 0x3e, 0x37, 0x48, 0x02, // vmovss xmm1, [rip+0x248373e]
        0xc5, 0xf2, 0x59, 0xc9, // vmulss xmm1, xmm1, xmm1
        0xc5, 0xf2, 0x59, 0xc8, // vmulss xmm1, xmm1, xmm0
        0xc5, 0xfa, 0x11, 0x48, 0x04, // vmovss [rax+4], xmm1
        0xc5, 0xfa, 0x10, 0x0d, 0x2d, 0x37, 0x48, 0x02, // vmovss xmm1, [rip+0x248372d]
        0xc5, 0xf2, 0x59, 0xc9, // vmulss xmm1, xmm1, xmm1
        0xc5, 0xf2, 0x59, 0xc0, // vmulss xmm1, xmm1, xmm0
        0xc5, 0xfa, 0x11, 0x40, 0x08, // vmovss [rax+8], xmm1
    ],
};

/// `rel32` from the end of an instruction at image offset `next` to `to`.
fn rel(to: usize, next: usize) -> [u8; 4] {
    ((to as i64 - next as i64) as i32).to_le_bytes()
}

/// What goes at [`LOD_SCALE`] (16 bytes): `mov eax, scale ; mov
/// [+0xa15e200], eax ; vmovd xmm0, eax ; nop`, so the call after it is
/// handed the same value in `xmm0`.
pub(crate) fn lod_scale_code(scale: f32) -> Vec<u8> {
    let mut c = vec![0xb8];
    c.extend(scale.to_bits().to_le_bytes());
    c.extend([0x89, 0x05]);
    c.extend(rel(LOD_SCALE_GLOBAL, LOD_SCALE.at + c.len() + 4));
    c.extend([0xc5, 0xf9, 0x6e, 0xc0, 0x90]);
    c
}

/// `mov dword [rip+d], value` storing to `global` from an instruction at
/// `at`, padded with `nop` to `len` bytes.
fn store_code(at: usize, global: usize, value: f32, len: usize) -> Vec<u8> {
    let mut c = vec![0xc7, 0x05];
    // (The displacement counts from the end of the instruction, past its
    // four bytes of value.)
    c.extend(rel(global, at + c.len() + 8));
    c.extend(value.to_bits().to_le_bytes());
    c.resize(len, 0x90);
    c
}

/// What goes at [`SMALL_CULL`] (16 bytes): the threshold stored to its
/// global.
pub(crate) fn small_cull_code(threshold: f32) -> Vec<u8> {
    store_code(SMALL_CULL.at, SMALL_CULL_GLOBAL, threshold, SMALL_CULL.bytes.len())
}

/// What goes at [`VEHICLE_LOD_BIAS`] (13 bytes): the bias stored to the
/// global its setter writes, the setter not called.
pub(crate) fn vehicle_lod_bias_code(bias: f32) -> Vec<u8> {
    store_code(VEHICLE_LOD_BIAS.at, VEHICLE_LOD_BIAS_GLOBAL, bias, VEHICLE_LOD_BIAS.bytes.len())
}

/// What goes at [`SHADOW_RES`] (35 bytes) for `resolution` (512, 768, 1024,
/// 1280, 1536 or 2048; `None` otherwise): 512 and 768 handed to the shadow
/// map outright (the table lookup jumped over), 1024 the title's own default,
/// 1280, 1536 and 2048 through its table.
fn shadow_res_code(resolution: u32) -> Option<Vec<u8>> {
    let mut code = SHADOW_RES.bytes.to_vec();
    let table_index = match resolution {
        512 | 768 => {
            code[7] = 0xbe; // mov esi, resolution
            code[8..12].copy_from_slice(&resolution.to_le_bytes());
            None
        }
        // (1024 is the `mov esi, 400h` already in the bytes.)
        1024 => None,
        1280 => Some(1u32),
        1536 => Some(0),
        2048 => Some(2),
        _ => return None,
    };
    match table_index {
        // `mov edx, index ; mov eax, edx`, then the table lookup.
        Some(index) => {
            code[12] = 0xba;
            code[13..17].copy_from_slice(&index.to_le_bytes());
            code[17..19].copy_from_slice(&[0x89, 0xd0]);
        }
        // `mov edx, 1 ; jmp +0x0b`, past the table lookup.
        None => code[12..19].copy_from_slice(&[0xba, 0x01, 0x00, 0x00, 0x00, 0xeb, 0x0b]),
    }
    Some(code)
}

/// What goes at [`SHADOW_CASCADE_COUNT`] (10 bytes) for `cascades`, 1 to 3
/// (`None` otherwise): the store's immediate.
fn shadow_cascade_code(cascades: u32) -> Option<Vec<u8>> {
    if !(1..=3).contains(&cascades) {
        return None;
    }
    let mut code = SHADOW_CASCADE_COUNT.bytes.to_vec();
    code[6..10].copy_from_slice(&cascades.to_le_bytes());
    Some(code)
}

/// What goes at [`SHADOW_DIST_EXT`] and [`SHADOW_DIST_CASCADES`] (8 bytes
/// each): `vxorps xmm0, xmm0, xmm0` in place of the settings read, so both
/// shadow distances come out 0.
fn shadow_dist_min_code() -> Vec<u8> {
    vec![0xc5, 0xf8, 0x57, 0xc0, 0x90, 0x90, 0x90, 0x90]
}

/// What goes at [`VOLUMETRIC_RES`] (46 bytes): `setg al` made nops, so the
/// map stays the 128 px the code loads and the 7 mips it adds.
fn low_volumetric_code() -> Vec<u8> {
    let mut code = VOLUMETRIC_RES.bytes.to_vec();
    code[16..19].copy_from_slice(&[0x90, 0x90, 0x90]);
    code
}

/// What goes at [`TREE_TESS_CALL`] (11 bytes): `mov cl, 0` in place of the
/// `treeTessellationEnabled` read, the call after it left.
fn tree_tess_off_code() -> Vec<u8> {
    let mut code = TREE_TESS_CALL.bytes.to_vec();
    code[0..6].copy_from_slice(&[0xb1, 0x00, 0x90, 0x90, 0x90, 0x90]);
    code
}

/// What goes at [`WORLD_LOD_DIST_SCALE`] (65 bytes) for `scale`: the three
/// squared LOD distances, read as the memory operand of the multiplies (16
/// bytes at a time, as the title's code reads them), multiplied by
/// `scale * scale` (built in `xmm1` and broadcast) and by the input the title
/// passes in `xmm0`, then stored to `[rax]`, `[rax+4]` and `[rax+8]`.
///
/// `xmm0` is read, never written: the title's code there keeps it (only
/// `xmm1` and `rax` change, both of which it overwrites itself), and nothing
/// shows it dead past the site. The table is the memory operand of the
/// multiplies: VEX-encoded instructions take unaligned operands, and the
/// table (`WORLD_LOD_TABLE_RVA`) is not 16-byte aligned. The two multiplies
/// by the table are factor * t, then * t again: factor * t * t, without a
/// second register for the table.
fn world_dist_scale_code(scale: f32) -> Vec<u8> {
    let mut code = Vec::with_capacity(WORLD_LOD_DIST_SCALE.bytes.len());
    code.push(0xb8); // mov eax, scale * scale
    code.extend_from_slice(&(scale * scale).to_bits().to_le_bytes());
    code.extend_from_slice(&[0xc5, 0xf9, 0x6e, 0xc8]); // vmovd xmm1, eax
    // Multiply scalar `xmm0[0]` BEFORE broadcasting so upper lanes of `xmm0`
    // (0.0 or caller garbage on a scalar input) never corrupt LOD1/LOD2.
    code.extend_from_slice(&[0xc5, 0xf2, 0x59, 0xc8]); // vmulss xmm1, xmm1, xmm0
    code.extend_from_slice(&[0xc5, 0xf0, 0xc6, 0xc9, 0x00]); // vshufps xmm1, xmm1, xmm1, 0
    // (Each 8 bytes: `vmulps xmm1, xmm1, [rip+table]`; the displacement counts
    // from the end of the instruction.)
    for at in [18usize, 26] {
        let disp = (WORLD_LOD_TABLE_RVA as i64 - (WORLD_LOD_DIST_SCALE.at + at + 8) as i64) as i32;
        code.extend_from_slice(&[0xc5, 0xf0, 0x59, 0x0d]);
        code.extend_from_slice(&disp.to_le_bytes());
    }
    code.extend_from_slice(&[0x48, 0x8b, 0x07]); // mov rax, [rdi]
    code.extend_from_slice(&[0xc5, 0xf8, 0x13, 0x08]); // vmovlps [rax], xmm1
    code.extend_from_slice(&[0xc4, 0xe3, 0x79, 0x17, 0x48, 0x08, 0x02]); // vextractps [rax+8], xmm1, 2
    code.resize(WORLD_LOD_DIST_SCALE.bytes.len(), 0x90);
    code
}

fn is_off(spec: &str) -> bool {
    let s = spec.trim();
    s.is_empty() || s == "0" || s.eq_ignore_ascii_case("off")
}

pub(crate) fn parse(spec: &str, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
    if is_off(spec) {
        return None;
    }
    spec.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v != 0.0 && range.contains(v))
}

/// A number in `range` for `var` from `get`; unset, empty, `0` or `off` is
/// `None` (the title's own value), and anything else is `Err` with why.
fn asked(
    get: &dyn Fn(&str) -> Option<String>,
    var: &str,
    range: std::ops::RangeInclusive<f32>,
) -> Result<Option<f32>, String> {
    let Some(spec) = get(var) else { return Ok(None) };
    if is_off(&spec) {
        return Ok(None);
    }
    parse(&spec, range.clone()).map(Some).ok_or_else(|| {
        format!(
            "{var}={spec}: expected {} to {}, or 0/off for the title's own",
            range.start(),
            range.end()
        )
    })
}

/// A value of a switch that has one, from `get`: `None` if unset or one of the
/// off spellings; `Err` with what was expected if the value is not one.
fn asked_switch<T>(
    get: &dyn Fn(&str) -> Option<String>,
    var: &str,
    expected: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Option<T>, String> {
    let Some(spec) = get(var) else { return Ok(None) };
    if is_off(&spec) {
        return Ok(None);
    }
    parse(&spec)
        .map(Some)
        .ok_or_else(|| format!("{var}={spec}: expected {expected}, or 0/off for the title's own"))
}

/// What a switch that has no value of its own says: `Some(true)` for on
/// (`1`, `on`, `true`, `yes`), `Some(false)` for off (`0`, `off`, `false`,
/// `no`, empty), `None` for anything else.
fn toggle(spec: &str) -> Option<bool> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" | "" => Some(false),
        _ => None,
    }
}

/// Whether a disable switch (`OCHIN_TREE_TESS=0|off|false|no`) asks to turn
/// the title's feature off; unset, empty, or `1`/`on`/`true`/`yes` leaves the
/// title's default (on) untouched. Another value is `Err` with why.
fn asked_disable(
    get: &dyn Fn(&str) -> Option<String>,
    var: &str,
) -> Result<Option<()>, String> {
    let Some(spec) = get(var) else { return Ok(None) };
    if spec.trim().is_empty() {
        return Ok(None);
    }
    toggle(&spec).map(|on| (!on).then_some(())).ok_or_else(|| {
        format!("{var}={spec}: expected 0/off to disable, or 1/on to leave it as the title has it")
    })
}

/// `OCHIN_LOW_SHADOWS=<n>`: 512, 768, 1024, 1280, 1536 or 2048, the
/// resolution forced on the sun's shadow map.
fn low_shadows(spec: &str) -> Option<(u32, Vec<u8>)> {
    let resolution = spec.trim().parse::<u32>().ok()?;
    Some((resolution, shadow_res_code(resolution)?))
}

/// `OCHIN_SHADOW_CASCADES=<n>`: 1 to 3, the cascades the sun's shadow is
/// drawn in (the title's 4).
fn shadow_cascades(spec: &str) -> Option<(u32, Vec<u8>)> {
    let cascades = spec.trim().parse::<u32>().ok()?;
    Some((cascades, shadow_cascade_code(cascades)?))
}

/// `OCHIN_SHADOW_DIST=low` (`min`, `1` or `on` as well): both shadow
/// distances at 0, the minimum.
fn shadow_dist(spec: &str) -> Option<Vec<u8>> {
    matches!(spec.trim().to_ascii_lowercase().as_str(), "low" | "min" | "1" | "on")
        .then(shadow_dist_min_code)
}

/// `OCHIN_LOW_VOLUMETRIC=1` (`on`, `low`, `128` or `true` as well): the
/// volumetric/reflection map at 128 px and 7 mips whatever the quality is.
fn low_volumetric(spec: &str) -> Option<Vec<u8>> {
    matches!(
        spec.trim().to_ascii_lowercase().as_str(),
        "1" | "on" | "low" | "128" | "true"
    )
    .then(low_volumetric_code)
}

/// `OCHIN_WORLD_DIST_SCALE=<s>`, 0.05 to 1.0: the squared world LOD0/LOD1/
/// LOD2 distances scale with `s * s` (1.0 is the title's own and is allowed
/// as it is in xmem's docs).
fn world_dist_scale(spec: &str) -> Option<(f32, Vec<u8>)> {
    if is_off(spec) {
        return None;
    }
    let scale = spec
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|s| s.is_finite() && (0.05..=1.0).contains(s))?;
    Some((scale, world_dist_scale_code(scale)))
}

/// Keeps `held` (globals by their offsets, and their values) at those values:
/// looked at twice a second, put back if the title stored another, and said
/// the first times.
#[cfg(windows)]
fn hold(base: usize, held: Vec<(usize, f32)>) {
    let spawned = std::thread::Builder::new().name("ochin-lod".into()).spawn(move || {
        let mut said = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            for &(offset, value) in &held {
                let at = (base + offset) as *mut u32;
                // SAFETY: an aligned global in the data of the title's
                // image, which stays mapped; the title reads and writes
                // it with plain 32-bit loads and stores as well.
                let was = f32::from_bits(unsafe { at.read_volatile() });
                if was == value {
                    continue;
                }
                // SAFETY: as above.
                unsafe { at.write_volatile(value.to_bits()) };
                if said < 16 {
                    said += 1;
                    tracing::info!(
                        global = format_args!("{offset:#x}"),
                        was,
                        now = value,
                        "detail: put back to what was asked"
                    );
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "detail: no thread to keep the values asked for");
    }
}

/// A field a switch sets: its place and code, what the title had there (as
/// much as can be said before it runs) and what was asked for, and the
/// globals kept at their values.
struct Patch {
    site: &'static Site,
    code: Vec<u8>,
    old: &'static str,
    new: String,
    globals: Vec<(usize, f32)>,
}

/// What the switches ask for, and those refused.
#[derive(Default)]
struct Plan {
    patches: Vec<Patch>,
    refused: Vec<String>,
}

impl Plan {
    /// Adds what `asked` says, or its refusal.
    fn add<T>(&mut self, asked: Result<Option<T>, String>, add: impl FnOnce(&mut Self, T)) {
        match asked {
            Ok(Some(value)) => add(self, value),
            Ok(None) => {}
            Err(why) => self.refused.push(why),
        }
    }
}

/// What the switches in `get` ask for (the environment, in a run). A switch
/// that is unset or off adds nothing: the title's own value stays.
fn plan(get: &dyn Fn(&str) -> Option<String>) -> Plan {
    let mut plan = Plan::default();
    plan.add(asked(get, "OCHIN_LOD_SCALE", 0.05..=1.0), |plan, s: f32| {
        let metres = s.clamp(0.0, 1.0) * 950.0 + 50.0;
        plan.patches.push(Patch {
            site: &LOD_SCALE,
            code: lod_scale_code(s),
            old: "the title's own",
            new: format!("{s} ({metres:.0} m)"),
            globals: vec![(LOD_SCALE_GLOBAL, s), (LOD_METRES_GLOBAL, metres)],
        });
    });
    plan.add(asked(get, "OCHIN_SMALL_CULL", 0.25..=16.0), |plan, t: f32| {
        plan.patches.push(Patch {
            site: &SMALL_CULL,
            code: small_cull_code(t),
            old: "the title's own",
            new: format!("{t}"),
            globals: vec![(SMALL_CULL_GLOBAL, t)],
        });
    });
    plan.add(asked(get, "OCHIN_VEHICLE_LOD_BIAS", -2.0..=4.0), |plan, b: f32| {
        plan.patches.push(Patch {
            site: &VEHICLE_LOD_BIAS,
            code: vehicle_lod_bias_code(b),
            old: "the title's own",
            new: format!("{b}"),
            globals: vec![(VEHICLE_LOD_BIAS_GLOBAL, b)],
        });
    });
    plan.add(
        asked_switch(get, "OCHIN_LOW_SHADOWS", "512, 768, 1024, 1280, 1536 or 2048", low_shadows),
        |plan, (resolution, code)| {
            plan.patches.push(Patch {
                site: &SHADOW_RES,
                code,
                old: "the title's own",
                new: format!("{resolution}px"),
                globals: Vec::new(),
            });
        },
    );
    plan.add(
        asked_switch(get, "OCHIN_SHADOW_CASCADES", "1, 2 or 3", shadow_cascades),
        |plan, (cascades, code)| {
            plan.patches.push(Patch {
                site: &SHADOW_CASCADE_COUNT,
                code,
                old: "4",
                new: format!("{cascades}"),
                globals: Vec::new(),
            });
        },
    );
    plan.add(asked_switch(get, "OCHIN_SHADOW_DIST", "low", shadow_dist), |plan, code: Vec<u8>| {
        plan.patches.push(Patch {
            site: &SHADOW_DIST_EXT,
            code: code.clone(),
            old: "the title's own",
            new: "0".into(),
            globals: Vec::new(),
        });
        plan.patches.push(Patch {
            site: &SHADOW_DIST_CASCADES,
            code,
            old: "the title's own",
            new: "0".into(),
            globals: Vec::new(),
        });
    });
    plan.add(
        asked_switch(get, "OCHIN_LOW_VOLUMETRIC", "1 or on", low_volumetric),
        |plan, code| {
            plan.patches.push(Patch {
                site: &VOLUMETRIC_RES,
                code,
                old: "the title's own",
                new: "128px/7mips".into(),
                globals: Vec::new(),
            });
        },
    );
    plan.add(asked_disable(get, "OCHIN_TREE_TESS"), |plan, ()| {
        plan.patches.push(Patch {
            site: &TREE_TESS_CALL,
            code: tree_tess_off_code(),
            old: "on",
            new: "off".into(),
            globals: Vec::new(),
        });
    });
    plan.add(
        asked_switch(get, "OCHIN_WORLD_DIST_SCALE", "0.05 to 1.0", world_dist_scale),
        |plan, (scale, code)| {
            plan.patches.push(Patch {
                site: &WORLD_LOD_DIST_SCALE,
                code,
                old: "1.0",
                new: format!("{scale:.2}"),
                globals: Vec::new(),
            });
        },
    );
    plan
}

/// The title's state-block reset (`0x4e8aa70`, build 1.0.2.1): five back-to-back
/// `clzero` loops zeroing `[rcx + 0x40, rcx + 0x7440)`. On Intel CPUs (which lack
/// AMD's `clzero` instruction), every invocation raises an illegal-instruction
/// exception into our VEH handler (~99% of all console-instruction faults).
const STATE_RESET_CLZERO: Site = Site {
    at: 0x04e8_aa70,
    what: "state-block reset clzero loops",
    bytes: &[
        0x0f, 0x01, 0xfc,                               // clzero
        0x48, 0x83, 0xc0, 0x40,                         // add rax, 40h
        0x4c, 0x39, 0xd0,                               // cmp rax, r10
        0x72, 0xf4,                                     // jb 0x4e8aa70
        0x4c, 0x89, 0xd0,                               // mov rax, r10
        0x49, 0x81, 0xc2, 0x80, 0x1b, 0x00, 0x00,       // add r10, 1B80h
        0x66, 0x2e, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, // (of a ten-byte nop)
    ],
};

/// Replacement on hosts without `clzero` (`larp #2230`): single `rep stosb` of
/// `0x7400` bytes from `rax & -64`, restoring `rdi`/`rcx`, then jumping to `0x4e8aafc`.
#[rustfmt::skip]
const STATE_RESET_REP_STOSB: [u8; 30] = [
    0x49, 0x89, 0xf8,             // mov r8, rdi
    0x49, 0x89, 0xc9,             // mov r9, rcx
    0x48, 0x89, 0xc7,             // mov rdi, rax
    0x48, 0x83, 0xe7, 0xc0,       // and rdi, -64
    0xb9, 0x00, 0x74, 0x00, 0x00, // mov ecx, 7400h
    0x31, 0xc0,                   // xor eax, eax
    0xf3, 0xaa,                   // rep stosb
    0x4c, 0x89, 0xc7,             // mov rdi, r8
    0x4c, 0x89, 0xc9,             // mov rcx, r9
    0xeb, 0x6e,                   // jmp short 0x4e8aafc
];

/// Replaces the `clzero` state-block reset loops with `rep stosb` on CPUs that
/// lack `clzero` (Intel; CPUID `0x8000_0008` EBX bit 0 == 0), eliminating ~99%
/// of illegal-instruction VEH faults (`larp #2230`). Opt-out: `OCHIN_PATCH_CLZERO=0`.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_intel_clzero(base: usize, size: usize) {
    if std::env::var_os("OCHIN_PATCH_CLZERO").is_some_and(|v| v == "0") {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    let has_clzero = {
        use std::arch::x86_64::__cpuid;
        #[allow(unused_unsafe)]
        unsafe {
            __cpuid(0x8000_0000).eax >= 0x8000_0008 && (__cpuid(0x8000_0008).ebx & 1) != 0
        }
    };
    #[cfg(not(target_arch = "x86_64"))]
    let has_clzero = true;
    if has_clzero {
        return;
    }
    // SAFETY: caller's promise; `write_site` verifies all 30 stock bytes first.
    let done = unsafe { write_site(base, size, &STATE_RESET_CLZERO, &STATE_RESET_REP_STOSB) };
    match done {
        Patched::Done => {
            tracing::info!("detail: patched state-reset clzero loops -> rep stosb (CPU lacks clzero)");
            println!("detail: Intel clzero -> rep stosb at title+{:#x}: Done", STATE_RESET_CLZERO.at);
        }
        other => {
            tracing::warn!(?other, "detail: state-reset clzero loops not patched");
        }
    }
}

/// Applies what the switches ask for, and keeps it so ([`hold`]); one
/// `detail:` line per field with the value the title had and the one asked
/// for, and a line for each switch refused.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    let plan = plan(&|name| std::env::var(name).ok());
    for why in &plan.refused {
        eprintln!("ochin-nvidia: {why}");
        tracing::warn!(why, "detail: switch refused");
    }
    let mut held = Vec::new();
    for Patch { site, code, old, new, globals } in plan.patches {
        // SAFETY: the caller's promise.
        let done = unsafe { write_site(base, size, site, &code) };
        let offset = format!("{:#x}", site.at);
        match done {
            Patched::Done => {
                tracing::info!(site = %offset, what = site.what, old, new = %new, "detail: patched");
            }
            Patched::Differs => {
                tracing::warn!(
                    site = %offset,
                    what = site.what,
                    "detail: not patched, the title's bytes there are not the ones expected (another build?)"
                );
            }
            Patched::Withheld => {
                tracing::warn!(site = %offset, what = site.what, "detail: withheld");
            }
            Patched::Failed(why) => {
                tracing::warn!(site = %offset, what = site.what, why, "detail: not patched");
            }
        }
        println!("detail: {}: {old} -> {new} at title+{offset}: {done:?}", site.what);
        // (Only in the build whose code writes these globals.)
        if done == Patched::Done {
            held.extend(globals);
        }
    }
    if !held.is_empty() {
        hold(base, held);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the `rel32` ending at `end` of `code` placed at `at` points.
    fn target(at: usize, code: &[u8], end: usize) -> usize {
        (at as i64 + end as i64 + i64::from(i32::from_le_bytes(code[end - 4..end].try_into().unwrap()))) as usize
    }

    #[test]
    fn the_places_are_the_titles_reads_of_its_settings() {
        // Each stores (or calls) where the module says.
        assert_eq!(target(LOD_SCALE.at, LOD_SCALE.bytes, 16), LOD_SCALE_GLOBAL);
        assert_eq!(target(SMALL_CULL.at, SMALL_CULL.bytes, 16), SMALL_CULL_GLOBAL);
        assert_eq!(target(VEHICLE_LOD_BIAS.at, VEHICLE_LOD_BIAS.bytes, 13), VEHICLE_LOD_BIAS_SETTER);
        // Sites verified in ApplySettings.
    }

    #[test]
    fn the_codes_store_the_value_where_the_title_did() {
        let lod = lod_scale_code(0.35);
        assert_eq!(lod.len(), LOD_SCALE.bytes.len());
        assert_eq!(lod[0], 0xb8);
        assert_eq!(f32::from_bits(u32::from_le_bytes(lod[1..5].try_into().unwrap())), 0.35);
        assert_eq!(lod[5..7], [0x89, 0x05]);
        assert_eq!(target(LOD_SCALE.at, &lod, 11), LOD_SCALE_GLOBAL);
        assert_eq!(lod[11..], [0xc5, 0xf9, 0x6e, 0xc0, 0x90], "vmovd xmm0, eax ; nop");

        for (site, global, code) in [
            (&SMALL_CULL, SMALL_CULL_GLOBAL, small_cull_code(2.5)),
            (&VEHICLE_LOD_BIAS, VEHICLE_LOD_BIAS_GLOBAL, vehicle_lod_bias_code(-0.5)),
        ] {
            assert_eq!(code.len(), site.bytes.len());
            assert_eq!(code[..2], [0xc7, 0x05], "mov dword [rip+d], imm32");
            // The displacement counts from the end of the 10-byte instruction.
            let disp = i32::from_le_bytes(code[2..6].try_into().unwrap());
            assert_eq!((site.at as i64 + 10 + i64::from(disp)) as usize, global);
            assert!(code[10..].iter().all(|&b| b == 0x90));
        }
        assert_eq!(f32::from_bits(u32::from_le_bytes(small_cull_code(2.5)[6..10].try_into().unwrap())), 2.5);
        assert_eq!(f32::from_bits(u32::from_le_bytes(vehicle_lod_bias_code(-0.5)[6..10].try_into().unwrap())), -0.5);
    }

    #[test]
    fn switches_parse() {
        assert_eq!(parse("0.35", 0.05..=1.0), Some(0.35));
        assert_eq!(parse(" 1 ", 0.05..=1.0), Some(1.0));
        assert_eq!(parse("0", 0.05..=1.0), None);
        assert_eq!(parse("off", 0.05..=1.0), None);
        assert_eq!(parse("", 0.05..=1.0), None);
        assert_eq!(parse("1.5", 0.05..=1.0), None);
        assert_eq!(parse("0.01", 0.05..=1.0), None);
        assert_eq!(parse("nan", 0.05..=1.0), None);
        assert_eq!(parse("-0.5", -2.0..=4.0), Some(-0.5));
        assert_eq!(parse("3.5", 0.25..=16.0), Some(3.5));
    }

    #[test]
    fn rage9_switches_parse() {
        // LOW_SHADOWS: the six resolutions, with the spaces around them.
        for (spec, resolution) in
            [("512", 512), ("768", 768), ("1024", 1024), ("1280", 1280), (" 1536 ", 1536), ("2048", 2048)]
        {
            assert_eq!(low_shadows(spec).map(|(r, _)| r), Some(resolution), "{spec}");
        }
        for spec in ["0", "off", "256", "4096", "512.0", "high", ""] {
            assert_eq!(low_shadows(spec), None, "{spec}");
        }
        // SHADOW_CASCADES: 1 to 3.
        assert_eq!(
            [1u32, 2, 3].map(|c| shadow_cascades(&c.to_string()).map(|(c, _)| c)),
            [Some(1), Some(2), Some(3)]
        );
        for spec in ["0", "4", "off", "three", ""] {
            assert_eq!(shadow_cascades(spec), None, "{spec}");
        }
        // SHADOW_DIST: low/min/1/on; 0 and off leave it.
        for spec in ["low", "min", "1", "on", " LOW "] {
            assert!(shadow_dist(spec).is_some(), "{spec}");
        }
        for spec in ["0", "off", "high", ""] {
            assert_eq!(shadow_dist(spec), None, "{spec}");
        }
        // LOW_VOLUMETRIC: 1/on/low/128/true.
        for spec in ["1", "on", "low", "128", "true", " ON "] {
            assert!(low_volumetric(spec).is_some(), "{spec}");
        }
        for spec in ["0", "off", "2", ""] {
            assert_eq!(low_volumetric(spec), None, "{spec}");
        }
        // TREE_TESS has no value of its own: 1/on (and true, yes) turns its
        // patch on, 0/off (and false, no) leaves the title's own.
        for spec in ["1", "on", "true", "yes", " ON "] {
            assert_eq!(toggle(spec), Some(true), "{spec}");
        }
        for spec in ["0", "off", "false", "no", "", " OFF "] {
            assert_eq!(toggle(spec), Some(false), "{spec}");
        }
        for spec in ["2", "low", "high", "1.0"] {
            assert_eq!(toggle(spec), None, "{spec}");
        }
        // WORLD_DIST_SCALE: 0.05 to 1.0, 1.0 allowed (xmem's docs), off for 0.
        for (spec, scale) in [("0.05", 0.05), ("0.5", 0.5), (" 1 ", 1.0)] {
            assert_eq!(world_dist_scale(spec).map(|(s, _)| s), Some(scale), "{spec}");
        }
        for spec in ["0", "off", "0.04", "1.5", "nan", "inf", ""] {
            assert_eq!(world_dist_scale(spec), None, "{spec}");
        }
    }

    /// The switches of a run, by name (all the others unset).
    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: std::collections::HashMap<&str, &str> = pairs.iter().copied().collect();
        move |name: &str| map.get(name).map(|value| (*value).to_owned())
    }

    #[test]
    fn unset_switches_leave_the_titles_values_alone() {
        // Nothing is patched, and nothing is refused: the title runs as it is.
        let unset = plan(&env(&[]));
        assert!(unset.patches.is_empty());
        assert!(unset.refused.is_empty());
        // The off spellings are unset too.
        let off = plan(&env(&[
            ("OCHIN_LOD_SCALE", "0"),
            ("OCHIN_SMALL_CULL", "off"),
            ("OCHIN_VEHICLE_LOD_BIAS", "0"),
            ("OCHIN_LOW_SHADOWS", "off"),
            ("OCHIN_SHADOW_CASCADES", "0"),
            ("OCHIN_SHADOW_DIST", "off"),
            ("OCHIN_LOW_VOLUMETRIC", "0"),
            ("OCHIN_TREE_TESS", "1"),
            ("OCHIN_WORLD_DIST_SCALE", "off"),
        ]));
        assert!(off.patches.is_empty(), "no field is patched");
        assert!(off.refused.is_empty(), "and nothing is refused");
    }

    #[test]
    fn out_of_range_values_are_refused_with_a_clear_message() {
        for (var, spec, expected) in [
            ("OCHIN_LOW_SHADOWS", "4096", "expected 512, 768, 1024, 1280, 1536 or 2048"),
            ("OCHIN_SHADOW_CASCADES", "4", "expected 1, 2 or 3"),
            ("OCHIN_SHADOW_DIST", "high", "expected low"),
            ("OCHIN_LOW_VOLUMETRIC", "2", "expected 1 or on"),
            ("OCHIN_TREE_TESS", "2", "expected 0/off to disable"),
            ("OCHIN_WORLD_DIST_SCALE", "1.5", "expected 0.05 to 1.0"),
            ("OCHIN_LOW_SHADOWS", "512.0", "expected 512, 768, 1024, 1280, 1536 or 2048"),
        ] {
            let plan = plan(&env(&[(var, spec)]));
            assert!(plan.patches.is_empty(), "{var}={spec} patched nothing");
            assert_eq!(plan.refused.len(), 1, "{var}={spec}");
            let why = &plan.refused[0];
            assert!(why.starts_with(&format!("{var}={spec}: ")), "{why}");
            assert!(why.contains(expected), "{why}");
        }
    }

    #[test]
    fn every_switch_plots_its_field_and_says_old_then_new() {
        let plan = plan(&env(&[
            ("OCHIN_LOW_SHADOWS", "768"),
            ("OCHIN_SHADOW_CASCADES", "2"),
            ("OCHIN_SHADOW_DIST", "low"),
            ("OCHIN_LOW_VOLUMETRIC", "on"),
            ("OCHIN_TREE_TESS", "0"),
            ("OCHIN_WORLD_DIST_SCALE", "0.5"),
        ]));
        assert!(plan.refused.is_empty());
        let fields: Vec<(&str, &str, &str)> =
            plan.patches.iter().map(|p| (p.site.what, p.old, p.new.as_str())).collect();
        assert_eq!(
            fields,
            vec![
                ("shadow map resolution", "the title's own", "768px"),
                ("shadow cascade count", "4", "2"),
                ("extended shadow distance", "the title's own", "0"),
                ("4-cascade shadow distance", "the title's own", "0"),
                ("volumetric/reflection map resolution", "the title's own", "128px/7mips"),
                ("tree tessellation", "on", "off"),
                ("world LOD distance scale", "1.0", "0.50"),
            ]
        );
        for patch in &plan.patches {
            assert!(patch.code.len() <= patch.site.bytes.len(), "{}", patch.site.what);
        }
    }

    #[test]
    fn the_older_switches_are_planned_too() {
        let plan = plan(&env(&[
            ("OCHIN_LOD_SCALE", "0.35"),
            ("OCHIN_SMALL_CULL", "2.5"),
            ("OCHIN_VEHICLE_LOD_BIAS", "0.5"),
        ]));
        assert!(plan.refused.is_empty());
        assert_eq!(plan.patches.len(), 3);
        assert!(plan.patches[0].new.starts_with("0.35 ("), "{}", plan.patches[0].new);
        assert_eq!(plan.patches[1].new, "2.5");
        assert_eq!(plan.patches[2].new, "0.5");
    }

    #[test]
    fn the_rage9_codes_store_or_skip_the_titles_values() {
        // The shadow map: 1024 kept as the title's own, table lookup skipped.
        let code = shadow_res_code(1024).unwrap();
        assert_eq!(code.len(), SHADOW_RES.bytes.len());
        assert_eq!(code[7..12], [0xbe, 0x00, 0x04, 0x00, 0x00]);
        assert_eq!(code[12..19], [0xba, 0x01, 0x00, 0x00, 0x00, 0xeb, 0x0b]);
        // 512 and 768 handed to the shadow map outright.
        for (resolution, bytes) in
            [(512u32, [0xbe, 0x00, 0x02, 0x00, 0x00]), (768, [0xbe, 0x00, 0x03, 0x00, 0x00])]
        {
            let code = shadow_res_code(resolution).unwrap();
            assert_eq!(code.len(), SHADOW_RES.bytes.len());
            assert_eq!(code[7..12], bytes);
            assert_eq!(code[12..19], [0xba, 0x01, 0x00, 0x00, 0x00, 0xeb, 0x0b]);
        }
        // 1280, 1536 and 2048 through the table, by its index.
        for (resolution, index) in [(1280u32, 1u32), (1536, 0), (2048, 2)] {
            let code = shadow_res_code(resolution).unwrap();
            assert_eq!(code.len(), SHADOW_RES.bytes.len());
            assert_eq!(code[12], 0xba, "mov edx, index");
            assert_eq!(code[13..17], index.to_le_bytes());
            assert_eq!(code[17..19], [0x89, 0xd0], "mov eax, edx");
        }
        assert_eq!(shadow_res_code(4096), None);
        // The cascades: the store's immediate.
        for cascades in 1..=3u32 {
            let code = shadow_cascade_code(cascades).unwrap();
            assert_eq!(code.len(), SHADOW_CASCADE_COUNT.bytes.len());
            assert_eq!(code[6..10], cascades.to_le_bytes());
        }
        // Both shadow distances zeroed.
        let code = shadow_dist_min_code();
        assert_eq!(code.len(), SHADOW_DIST_EXT.bytes.len());
        assert_eq!(code.len(), SHADOW_DIST_CASCADES.bytes.len());
        assert_eq!(code, [0xc5, 0xf8, 0x57, 0xc0, 0x90, 0x90, 0x90, 0x90]);
        // The volumetric map: only `setg al` made nops.
        let code = low_volumetric_code();
        assert_eq!(code.len(), VOLUMETRIC_RES.bytes.len());
        assert_eq!(code[16..19], [0x90, 0x90, 0x90]);
        assert_eq!(code[..16], VOLUMETRIC_RES.bytes[..16]);
        assert_eq!(code[19..], VOLUMETRIC_RES.bytes[19..]);
        // Tree tessellation: `mov cl, 0`, the call after it left.
        let code = tree_tess_off_code();
        assert_eq!(code.len(), TREE_TESS_CALL.bytes.len());
        assert_eq!(code[..6], [0xb1, 0x00, 0x90, 0x90, 0x90, 0x90]);
        assert_eq!(code[6..], TREE_TESS_CALL.bytes[6..]);
    }

    #[test]
    fn the_world_dist_scale_code_scales_the_tables_squares() {
        let code = world_dist_scale_code(0.5);
        assert_eq!(code.len(), WORLD_LOD_DIST_SCALE.bytes.len());
        assert_eq!(code[0], 0xb8, "mov eax, scale * scale");
        assert_eq!(f32::from_bits(u32::from_le_bytes(code[1..5].try_into().unwrap())), 0.25);
        assert_eq!(code[5..9], [0xc5, 0xf9, 0x6e, 0xc8], "vmovd xmm1, eax");
        assert_eq!(code[9..13], [0xc5, 0xf2, 0x59, 0xc8], "vmulss xmm1, xmm1, xmm0");
        assert_eq!(code[13..18], [0xc5, 0xf0, 0xc6, 0xc9, 0x00], "vshufps xmm1, xmm1, xmm1, 0");
        // The table twice, as the memory operand of the multiplies (factor * t,
        // then * t): the displacements count from the end of each 8-byte
        // instruction, to the table.
        for (at, end) in [(18usize, 26usize), (26, 34)] {
            assert_eq!(code[at..at + 4], [0xc5, 0xf0, 0x59, 0x0d], "vmulps xmm1, xmm1, [rip+table]");
            let disp = i32::from_le_bytes(code[at + 4..at + 8].try_into().unwrap());
            assert_eq!(
                (WORLD_LOD_DIST_SCALE.at as i64 + end as i64 + i64::from(disp)) as usize,
                WORLD_LOD_TABLE_RVA
            );
        }
        assert_eq!(
            code[34..48],
            [
                0x48, 0x8b, 0x07, // mov rax, [rdi]
                0xc5, 0xf8, 0x13, 0x08, // vmovlps [rax], xmm1
                0xc4, 0xe3, 0x79, 0x17, 0x48, 0x08, 0x02, // vextractps [rax+8], xmm1, 2
            ]
        );
        assert!(code[48..].iter().all(|&b| b == 0x90), "the rest nops");
        // `xmm0` is read once as scalar (`vmulss xmm1, xmm1, xmm0`) before the
        // broadcast so upper lanes of `xmm0` never corrupt LOD1/LOD2, and `xmm0`
        // is never overwritten.
        assert_eq!(code.windows(4).filter(|w| *w == [0xc5, 0xf2, 0x59, 0xc8]).count(), 1);
    }

    #[test]
    fn intel_clzero_patch_matches_stock_length_and_refuses_mismatch() {
        assert_eq!(STATE_RESET_CLZERO.bytes.len(), STATE_RESET_REP_STOSB.len());
        assert_eq!(STATE_RESET_CLZERO.bytes.len(), 30);
        #[cfg(windows)]
        {
            let mut buf = [0u8; 30];
            buf.copy_from_slice(STATE_RESET_CLZERO.bytes);
            let site = Site { at: 0, what: "test clzero", bytes: STATE_RESET_CLZERO.bytes };
            let got = unsafe { write_site(buf.as_mut_ptr() as usize, buf.len(), &site, &STATE_RESET_REP_STOSB) };
            assert_eq!(got, Patched::Done);
            assert_eq!(buf, STATE_RESET_REP_STOSB);

            let mut other = [0u8; 30];
            other.copy_from_slice(STATE_RESET_CLZERO.bytes);
            other[9] = 0xc8;
            let got = unsafe { write_site(other.as_mut_ptr() as usize, other.len(), &site, &STATE_RESET_REP_STOSB) };
            assert_eq!(got, Patched::Differs);
        }
    }
}
