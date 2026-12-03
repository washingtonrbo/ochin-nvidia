//! Sharpening after DLSS: AMD's CAS (`OCHIN_SHARPENER=cas`, only on a scene
//! picture that is 8-bit display colour (R8G8B8A8_UNORM), as the presented
//! plane is when the title presents two planes; else NIS, [`sharpener`]) or NVIDIA Image Scaling's NVSharpen (the SDK's
//! sharpen-only pass, `NIS_SCALER=0`, output the size of its input), on the
//! title's tone-mapped scene at the present ([`at_present`]) or, where that
//! cannot be had, on the texture DLSS upscaled into, recorded right after the
//! DLSS evaluation in the title's list ([`after_dlss`], called by
//! [`crate::streamline`]'s `evaluate`).
//!
//! `OCHIN_SHARPEN=0..2.0` (a float, [`MAX`]; default 0; above 1 goes past each filter's own most): the sharpness. 0, unset
//! or anything that is not a number: off, and nothing is recorded (one atomic
//! load per upscaling). Live: the F1 menu's SHARPEN AMOUNT changes it at once
//! ([`set`]), and a `OCHIN_HOT_AB` file overrides it ([`crate::hot::over`]).
//! It does nothing without DLSS (no DLSS evaluation, no pass): the title's
//! own FidelityFX has its own sharpening.
//!
//! Where it sits: with two presented planes (Series S: the scene, and the
//! interface on a plane of its own) the scene plane is sharpened into a
//! texture of ours at the present, after the title's tone mapping and other
//! post-processing and before our compose puts the
//! interface over it. NIS asks for display-referred input after tone
//! mapping. The sharpened texture is also what frame generation is given as
//! the colour without the interface, so it and the back buffer differ by the
//! interface alone.
//!
//! With one plane (Series X) the interface is already drawn into it and the
//! copy without it was taken earlier, so the pass stays on DLSS's output,
//! which is linear HDR before the title's tone mapping
//! (R16G16B16A16_FLOAT). `OCHIN_SHARPEN_AT=dlss` (read once) keeps it there
//! for two planes too. A float texture is sharpened in NIS's HDR linear mode
//! (`NIS_HDR_MODE_LINEAR`: luminance 1.0 = 80 nits, up to 12.5), a UNORM one
//! in the SDR mode; `OCHIN_SHARPEN_HDR=0`/`1` (read once) forces SDR or
//! linear on DLSS's output. Movies are not sharpened at the present, nor is
//! anything when DLSS upscaled nothing in the last two seconds.
//!
//! How, on DLSS's output: it (in the unordered access state DLSS left it in) is copied
//! into a texture of ours of the same size and format, NVSharpen reads that
//! copy and writes the output back, and the output is left as DLSS left it.
//! The copy is made again when the output's size or format changes (each
//! list that used the old one keeps it alive until it is reset). One copy and
//! one dispatch per upscaling; the extra memory is one output-sized texture
//! (16 MB at 1920x1080 in RGBA16F), made only once the pass first runs.
//!
//! CAS (`sharpen/cas.hlsl`, MIT) wants linear colour after tone mapping: the
//! pass squares the 8-bit plane's display colour and takes the root of what
//! it writes (gamma 2.0, AMD's own suggestion). It has no test for an edge's
//! direction, which NIS does. Its weight is `OCHIN_SHARPEN` of the most AMD
//! allows (1/5); AMD's own range, 1/8 to 1/5, is 0.625 to 1. Until it is
//! compiled, and on anything but that plane, NIS is used.
//!
//! NIS's shader is the SDK's, unchanged (`sharpen/`, MIT, see its LICENSE),
//! compiled at run time by [`crate::hlsl`] (the system's `D3DCompile`,
//! `cs_5_1`, DXC as the fallback) on a thread of its own the first time it
//! is needed: until it is made, upscalings are not sharpened (no hitch on
//! the title's thread). The constants are NIS_Config.h's
//! `NVSharpenUpdateConfig`, ported in [`config`].

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The switch.
pub(crate) const SWITCH: &str = "OCHIN_SHARPEN";

/// Which sharpener: `cas`, or NIS (anything else).
pub(crate) const SHARPENER: &str = "OCHIN_SHARPENER";

const MAIN: &str = include_str!("sharpen/NIS_Main.hlsl");
const SCALER: &str = include_str!("sharpen/NIS_Scaler.hlsli");
const CAS: &str = include_str!("sharpen/cas.hlsl");

/// Pixels of a thread group of CAS (width and height).
const CAS_GROUP: u32 = 8;

/// Pixels of a thread group's block (width and height) and its threads:
/// NIS_Config.h's `NISOptimizer` for sharpening only on NVIDIA (32x32, 128).
const BLOCK: u32 = 32;
const THREADS: u32 = 128;

/// The root signature put on the SDK's `main`: its constant buffer as root
/// constants ([`WORDS`]), the input and output, its linear clamp sampler.
const RS: &str = "RootConstants(num32BitConstants=28, b0), DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)";

/// The 32-bit words of NIS's constant buffer (`NISConfig`).
const WORDS: usize = 28;

/// The most the switch takes: 1 is each filter's own most (NIS's slider
/// end, AMD's 1/5 for CAS); above it both go on past it (user, 2026-12-03:
/// 1 is "more suited as a medium setting").
pub(crate) const MAX: f32 = 2.0;

/// The sharpness the switch names: a number in 0..=MAX (clamped); anything
/// else is 0, off.
pub(crate) fn parse(value: &str) -> f32 {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map_or(0.0, |v| v.clamp(0.0, MAX))
}

/// The sharpness now, as bits (read at start, changed by [`set`]).
fn cell() -> &'static AtomicU32 {
    static CELL: OnceLock<AtomicU32> = OnceLock::new();
    CELL.get_or_init(|| AtomicU32::new(std::env::var(SWITCH).map_or(0.0, |v| parse(&v)).to_bits()))
}

/// The sharpness for the upscaling being recorded: a `OCHIN_HOT_AB`
/// file's value, else the one set at start or by the menu. One atomic load
/// each when no hot file is active.
pub(crate) fn strength() -> f32 {
    if let Some(v) = crate::hot::over(SWITCH) {
        return parse(&v);
    }
    f32::from_bits(cell().load(Relaxed))
}

/// The F1 menu changed the switch to `value` (from the next upscaling on).
pub(crate) fn set(value: &str) {
    cell().store(parse(value).to_bits(), Relaxed);
}

fn is_cas(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("cas")
}

fn sharpener_cell() -> &'static AtomicBool {
    static CELL: OnceLock<AtomicBool> = OnceLock::new();
    CELL.get_or_init(|| AtomicBool::new(std::env::var(SHARPENER).is_ok_and(|v| is_cas(&v))))
}

/// Whether CAS is asked (a `OCHIN_HOT_AB` file's value, else the one set at
/// start or by the menu).
pub(crate) fn sharpener() -> bool {
    crate::hot::over(SHARPENER).map_or_else(|| sharpener_cell().load(Relaxed), |v| is_cas(&v))
}

/// The F1 menu changed the sharpener to `value` (from the next present on).
pub(crate) fn set_sharpener(value: &str) {
    sharpener_cell().store(is_cas(value), Relaxed);
}

/// `OCHIN_SHARPEN_HDR`: `0` SDR mode, `1` HDR linear mode, unset: by the
/// texture's format (float: linear).
fn hdr_switch() -> Option<bool> {
    static SWITCH_HDR: OnceLock<Option<bool>> = OnceLock::new();
    *SWITCH_HDR.get_or_init(|| {
        match std::env::var("OCHIN_SHARPEN_HDR")
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some("0") => Some(false),
            Some("1") => Some(true),
            _ => None,
        }
    })
}

/// Whether two-plane presents are sharpened at the present
/// (`OCHIN_SHARPEN_AT=dlss`: not, on DLSS's output as before).
fn at_present_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("OCHIN_SHARPEN_AT").map_or(true, |v| !v.trim().eq_ignore_ascii_case("dlss")))
}

/// Whether the last present was sharpened: DLSS's output is then left alone.
static AT_PRESENT: AtomicBool = AtomicBool::new(false);

/// Whether textures of `format` hold linear float colour (NIS's HDR linear
/// mode), not UNORM display colour.
fn is_float(format: DXGI_FORMAT) -> bool {
    matches!(format.0, 1 | 2 | 9 | 10 | 26)
}

/// NIS_Config.h's `NISConfig` for sharpening a `size` region at the corner
/// of a `texture`-sized input into the same place of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Config {
    pub detect_ratio: f32,
    pub detect_thres: f32,
    pub min_contrast_ratio: f32,
    pub ratio_norm: f32,
    pub contrast_boost: f32,
    pub eps: f32,
    pub sharp_start_y: f32,
    pub sharp_scale_y: f32,
    pub sharp_strength_min: f32,
    pub sharp_strength_scale: f32,
    pub sharp_limit_min: f32,
    pub sharp_limit_scale: f32,
    pub scale: [f32; 2],
    pub dst_norm: [f32; 2],
    pub src_norm: [f32; 2],
    pub size: [u32; 2],
}

impl Config {
    /// The constant buffer's words, in its order (`NIS_Main.hlsl`'s `cb`):
    /// the input viewport and the output viewport are both at 0, 0 and
    /// `size`.
    pub(crate) fn words(&self) -> [u32; WORDS] {
        let f = |v: f32| v.to_bits();
        [
            f(self.detect_ratio),
            f(self.detect_thres),
            f(self.min_contrast_ratio),
            f(self.ratio_norm),
            f(self.contrast_boost),
            f(self.eps),
            f(self.sharp_start_y),
            f(self.sharp_scale_y),
            f(self.sharp_strength_min),
            f(self.sharp_strength_scale),
            f(self.sharp_limit_min),
            f(self.sharp_limit_scale),
            f(self.scale[0]),
            f(self.scale[1]),
            f(self.dst_norm[0]),
            f(self.dst_norm[1]),
            f(self.src_norm[0]),
            f(self.src_norm[1]),
            0,
            0,
            self.size[0],
            self.size[1],
            0,
            0,
            self.size[0],
            self.size[1],
            0,
            0,
        ]
    }
}

/// `NVSharpenUpdateConfig` (NIS_Config.h, SDK v1.0.3) for `sharpness`
/// (clamped to 0..=MAX; above 1 NIS's slider goes on past its end on the
/// same lines), a `size` region of a `texture`-sized input and
/// output, in the HDR linear mode or not. `None` for an empty one.
pub(crate) fn config(
    sharpness: f32,
    size: [u32; 2],
    texture: [u32; 2],
    hdr: bool,
) -> Option<Config> {
    if size.contains(&0) || texture.contains(&0) {
        return None;
    }
    let sharpness = sharpness.clamp(0.0, MAX);
    // 0..1 to -0.5..0.5 (MAX: on to 1.5), with other ranges below and above the middle: 0
    // sharpens (nearly) nothing, 1 does not over-sharpen.
    let slider = sharpness - 0.5;
    let max_scale = if slider >= 0.0 { 1.25 } else { 1.75 };
    let min_scale = if slider >= 0.0 { 1.25 } else { 1.0 };
    let limit_scale = if slider >= 0.0 { 1.25 } else { 1.0 };
    let detect_ratio = 2.0 * 1127.0 / 1024.0;
    let (
        detect_thres,
        min_contrast,
        max_contrast,
        strength_min,
        strength_max,
        limit_min,
        limit_max,
        start_y,
        end_y,
    ) = if hdr {
        (
            32.0 / 1024.0,
            1.5f32,
            5.0f32,
            (0.4 + slider * min_scale * 1.1f32).max(0.0),
            2.2 + slider * max_scale * 1.8,
            (0.10 + slider * limit_scale * 0.28f32).max(0.06),
            0.6 + slider * limit_scale * 0.6,
            0.3f32,
            0.5f32,
        )
    } else {
        (
            64.0 / 1024.0,
            2.0,
            10.0,
            (0.4 + slider * min_scale * 1.2f32).max(0.0),
            1.6 + slider * max_scale * 1.8,
            (0.14 + slider * limit_scale * 0.32f32).max(0.1),
            0.5 + slider * limit_scale * 0.6,
            0.45,
            0.9,
        )
    };
    let norm = [1.0 / texture[0] as f32, 1.0 / texture[1] as f32];
    Some(Config {
        detect_ratio,
        detect_thres,
        min_contrast_ratio: min_contrast,
        ratio_norm: 1.0 / (max_contrast - min_contrast),
        contrast_boost: 1.0,
        eps: 1.0 / 255.0,
        sharp_start_y: start_y,
        sharp_scale_y: 1.0 / (end_y - start_y),
        sharp_strength_min: strength_min,
        sharp_strength_scale: strength_max - strength_min,
        sharp_limit_min: limit_min,
        sharp_limit_scale: limit_max - limit_min,
        scale: [1.0, 1.0],
        dst_norm: norm,
        src_norm: norm,
        size,
    })
}

/// The shader's source: the SDK's `NIS_Main.hlsl` with `NIS_Scaler.h` put
/// in place of its `#include` (our compilers get no include handler), our
/// root signature on `main`, and the defines for sharpening only.
fn source(hdr: bool) -> String {
    let main = MAIN
        .replacen("#include \"NIS_Scaler.h\"", SCALER, 1)
        .replacen(
            "[numthreads(NIS_THREAD_GROUP_SIZE, 1, 1)]",
            "[RootSignature(OCHIN_NIS_RS)]\n[numthreads(NIS_THREAD_GROUP_SIZE, 1, 1)]",
            1,
        );
    format!(
        "#define NIS_SCALER 0\n#define NIS_HDR_MODE {}\n#define NIS_BLOCK_WIDTH {BLOCK}\n#define NIS_BLOCK_HEIGHT {BLOCK}\n\
         #define NIS_THREAD_GROUP_SIZE {THREADS}\n#define NIS_USE_HALF_PRECISION 0\n#define OCHIN_NIS_RS \"{RS}\"\n{main}",
        u32::from(hdr)
    )
}

/// CAS's source with our root signature.
fn cas_source() -> String {
    format!("#define OCHIN_CAS_RS \"{RS}\"\n{CAS}")
}

/// What one upscaling's pass does, decided from its output texture alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plan {
    pub strength: f32,
    pub hdr: bool,
    /// CAS, not NIS.
    pub cas: bool,
    /// The format the copy is read as, and the output written as.
    pub read: DXGI_FORMAT,
    pub store: DXGI_FORMAT,
    /// The region sharpened (the upscaling's output size, inside the texture).
    pub size: [u32; 2],
    pub groups: [u32; 2],
    pub config: Config,
}

impl Plan {
    /// The same pass with CAS, if the plane is 8-bit display colour.
    fn with_cas(&self) -> Option<Plan> {
        (!self.hdr && self.store == DXGI_FORMAT_R8G8B8A8_UNORM).then(|| Plan {
            cas: true,
            groups: self.size.map(|s| s.div_ceil(CAS_GROUP)),
            ..*self
        })
    }

    fn kind(&self) -> usize {
        if self.cas { KIND_CAS } else { usize::from(self.hdr) }
    }

    /// The root constants of the pass's shader.
    fn words(&self) -> [u32; WORDS] {
        if !self.cas {
            return self.config.words();
        }
        let mut words = [0; WORDS];
        words[0] = cas_peak(self.strength).to_bits();
        words[1..3].copy_from_slice(&self.size);
        words
    }
}

/// CAS's weight at `strength`: up to 1, that much of AMD's most, 1/5.
/// Above 1 the edge gain -4w/(1+4w) (4 at 1/5) grows on in a line, 8 at
/// MAX (w = -2/9): the weight nears -1/4, where the filter divides by
/// zero, but never reaches it.
fn cas_peak(strength: f32) -> f32 {
    let s = strength.clamp(0.0, MAX);
    if s <= 1.0 {
        return -0.2 * s;
    }
    let gain = 4.0 * s;
    -gain / (4.0 + 4.0 * gain)
}

/// Why an upscaling is not sharpened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// The switch is 0: nothing is recorded.
    Off,
    /// The output cannot take the pass (said once).
    Unsupported(&'static str),
}

/// The pass for an upscaling at `strength` into `output` (its description,
/// in the D3D12 `state` DLSS left it in) at `size`; `hdr` forces the mode.
pub(crate) fn plan(
    strength: f32,
    output: &D3D12_RESOURCE_DESC,
    state: u32,
    size: [u32; 2],
    hdr: Option<bool>,
) -> Result<Plan, Skip> {
    if strength.is_nan() || strength <= 0.0 {
        return Err(Skip::Off);
    }
    if output.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || output.MipLevels != 1
        || output.DepthOrArraySize != 1
        || output.SampleDesc.Count != 1
    {
        return Err(Skip::Unsupported(
            "the output is not a plain 2D texture (mips, array or samples)",
        ));
    }
    if output.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0
        || state != D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32
    {
        return Err(Skip::Unsupported(
            "the output is not in the unordered access state",
        ));
    }
    let (Some(read), Some(store)) = (
        crate::upscale_fallback::read_format(output.Format),
        crate::upscale_fallback::store_format(output.Format),
    ) else {
        return Err(Skip::Unsupported(
            "the output's format cannot be written by a shader",
        ));
    };
    let texture = [
        u32::try_from(output.Width).unwrap_or(u32::MAX),
        output.Height,
    ];
    let size = [size[0].min(texture[0]), size[1].min(texture[1])];
    let hdr = hdr.unwrap_or_else(|| is_float(output.Format));
    let config =
        config(strength, size, texture, hdr).ok_or(Skip::Unsupported("an empty output"))?;
    Ok(Plan {
        strength,
        hdr,
        cas: false,
        read,
        store,
        size,
        groups: [size[0].div_ceil(BLOCK), size[1].div_ceil(BLOCK)],
        config,
    })
}

/// A compiled pass: its root signature (from the shader's code) and pipeline.
#[derive(Clone)]
struct Pipe {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

enum Built {
    Compiling,
    Ready(Pipe),
    Failed,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Built {}

/// The SDR and the HDR linear pass of NIS, and CAS, made at the first ask on a thread of their own.
static PIPES: Mutex<[Option<Built>; 3]> = Mutex::new([None, None, None]);

/// CAS's place in [`PIPES`] (NIS's are 0, SDR, and 1, HDR linear).
const KIND_CAS: usize = 2;

/// The pass in the mode asked for, if made; the first ask starts making it.
fn pipe(kind: usize) -> Option<Pipe> {
    let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
    match &pipes[kind] {
        Some(Built::Ready(p)) => return Some(p.clone()),
        Some(_) => return None,
        None => {}
    }
    pipes[kind] = Some(Built::Compiling);
    drop(pipes);
    let spawned = std::thread::Builder::new()
        .name("darner-sharpen-compile".into())
        .spawn(move || {
            let made = make(kind);
            let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
            pipes[kind] = Some(made.map_or(Built::Failed, Built::Ready));
        });
    if spawned.is_err() {
        PIPES.lock().unwrap_or_else(|e| e.into_inner())[kind] = Some(Built::Failed);
    }
    None
}

fn mode_name(kind: usize) -> &'static str {
    ["NIS SDR", "NIS HDR linear", "CAS"][kind]
}

/// Compiles and makes the pass (logged with the compiler and the time it took).
fn make(kind: usize) -> Option<Pipe> {
    let host = crate::host::host()?;
    let began = std::time::Instant::now();
    let compiled = if kind == KIND_CAS {
        crate::hlsl::compile_compute_by("CAS sharpen", &cas_source())
    } else {
        crate::hlsl::compile_compute_by("NIS sharpen", &source(kind == 1))
    };
    let ms = began.elapsed().as_secs_f64() * 1000.0;
    let (code, compiler) = match compiled {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, ms, mode = mode_name(kind), "{SWITCH}: the sharpen shader did not compile; no sharpening");
            return None;
        }
    };
    // SAFETY: the code's own bytes; the root signature is inside it.
    let made = unsafe {
        host.device
            .CreateRootSignature::<ID3D12RootSignature>(0, &code)
            .and_then(|root| {
                let pso = host
                    .device
                    .CreateComputePipelineState::<ID3D12PipelineState>(
                        &D3D12_COMPUTE_PIPELINE_STATE_DESC {
                            pRootSignature: std::mem::transmute_copy(&root),
                            CS: D3D12_SHADER_BYTECODE {
                                pShaderBytecode: code.as_ptr().cast(),
                                BytecodeLength: code.len(),
                            },
                            ..Default::default()
                        },
                    )?;
                Ok(Pipe { root, pso })
            })
    };
    match made {
        Ok(p) => {
            tracing::info!(
                compiler = match compiler {
                    crate::hlsl::Compiler::System => "D3DCompile cs_5_1",
                    crate::hlsl::Compiler::Dxc => "DXC cs_6_0",
                },
                ms = format_args!("{ms:.0}"),
                bytes = code.len(),
                mode = mode_name(kind),
                "{SWITCH}: sharpen shader compiled; upscalings are sharpened from now on"
            );
            Some(p)
        }
        Err(e) => {
            tracing::warn!(error = %e, mode = mode_name(kind), "{SWITCH}: the sharpen pipeline was not made; no sharpening");
            None
        }
    }
}

/// Upscalings recorded at once: a slot's two views are written again only
/// after this many more, long after the frame that read them has run.
const RING: u32 = 32;

/// The views and the copy of the output.
struct Pass {
    views: ID3D12DescriptorHeap,
    step: u32,
    next: u32,
    /// The copy, and the output's width, height and format it was made for.
    copy: Option<(ID3D12Resource, (u64, u32, i32))>,
    /// The sharpened planes of the last presents, and the plane's width,
    /// height and format they were made for.
    shown: Vec<ID3D12Resource>,
    shown_key: (u64, u32, i32),
    shown_next: usize,
}

/// Sharpened planes in turn: frame generation may still read the last one
/// (on another queue) when the next present is recorded.
const SHOWN: usize = 3;

// SAFETY: D3D12 objects are free-threaded; the rest is behind the mutex.
unsafe impl Send for Pass {}

static PASS: Mutex<Option<Pass>> = Mutex::new(None);
static SHARPENED: AtomicU64 = AtomicU64::new(0);

/// After DLSS recorded an upscaling into `output` (a host texture, in D3D12
/// state `state`) at `size` on `list`: the sharpening, when the switch is on.
/// Whether it was recorded. With the switch at 0 this is one atomic load.
pub(crate) fn after_dlss(
    list: &crate::host::HostList,
    output: &ID3D12Resource,
    state: u32,
    size: [u32; 2],
) -> bool {
    let strength = strength();
    if strength <= 0.0 || AT_PRESENT.load(Relaxed) {
        return false;
    }
    // SAFETY: a live texture.
    let desc = unsafe { output.GetDesc() };
    let plan = match plan(strength, &desc, state, size, hdr_switch()) {
        Ok(p) => p,
        Err(Skip::Off) => return false,
        Err(Skip::Unsupported(why)) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    format = desc.Format.0,
                    "{SWITCH}: the DLSS output is not sharpened: {why}"
                )
            });
            return false;
        }
    };
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| {
        tracing::info!(
            strength = plan.strength,
            format = desc.Format.0,
            mode = mode_name(plan.kind()),
            size = ?plan.size,
            "{SWITCH}: NIS NVSharpen on the DLSS output, in the title's list right after the DLSS evaluation (before tone mapping, the interface and frame generation's tags); compiling the shader"
        );
    });
    let Some(pipe) = pipe(plan.kind()) else {
        return false;
    };
    let Some(host) = crate::host::host() else {
        return false;
    };
    let recorded = record(host, list, output, &desc, &plan, &pipe);
    if recorded {
        let n = SHARPENED.fetch_add(1, Relaxed) + 1;
        if n == 1 {
            tracing::info!(
                strength = plan.strength,
                mode = mode_name(plan.kind()),
                "{SWITCH}: first upscaling sharpened"
            );
        }
    }
    recorded
}

/// Records the copy, the dispatch and their barriers. The output ends in the
/// unordered access state it came in.
fn record(
    host: &crate::host::Host,
    list: &crate::host::HostList,
    output: &ID3D12Resource,
    desc: &D3D12_RESOURCE_DESC,
    plan: &Plan,
    pipe: &Pipe,
) -> bool {
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = ready(host, &mut pass) else { return false };
    let key = (desc.Width, desc.Height, desc.Format.0);
    if p.copy.as_ref().is_none_or(|(_, k)| *k != key) {
        // The old copy (if any) lives on in the lists that used it until they are reset.
        p.copy = None;
        let copy_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: desc.Width,
            Height: desc.Height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a texture of ours, in the state every pass leaves it in.
        let result = unsafe {
            host.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &copy_desc,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                None,
                &mut made,
            )
        };
        match (result, made) {
            (Ok(()), Some(texture)) => {
                tracing::info!(
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "{SWITCH}: sharpen copy texture made"
                );
                p.copy = Some((texture, key));
            }
            (result, _) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::warn!(error = ?result.err(), "{SWITCH}: the sharpen copy texture was not made; no sharpening"));
                return false;
            }
        }
    }
    let Some((copy, _)) = p.copy.clone() else {
        return false;
    };
    let copy = &copy;
    let l = &list.list;
    list.keep(copy);
    use crate::host::transition;
    let (uav, source, dest, read) = (
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    );
    // SAFETY: an open list; live textures; a views slot no frame in flight reads.
    unsafe {
        l.ResourceBarrier(&[
            transition(output, uav, source),
            transition(copy, read, dest),
        ]);
        l.CopyTextureRegion(
            &D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(copy),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            },
            0,
            0,
            0,
            &D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(output),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            },
            None,
        );
        l.ResourceBarrier(&[
            transition(output, source, uav),
            transition(copy, dest, read),
        ]);
        dispatch(host, l, p, copy, output, plan, pipe);
        // What reads the output next (the title's post-processing) sees all of it.
        l.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::transmute_copy(output),
                }),
            },
        }]);
    }
    true
}

/// The pass's descriptor heap, made at the first ask.
fn ready<'a>(host: &crate::host::Host, pass: &'a mut Option<Pass>) -> Option<&'a mut Pass> {
    if pass.is_none() {
        // SAFETY: a descriptor heap of ours.
        let made = unsafe {
            host.device
                .CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2 * RING,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
        };
        match made {
            Ok(views) => {
                // SAFETY: a query.
                let step = unsafe {
                    host.device
                        .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                };
                *pass = Some(Pass {
                    views,
                    step,
                    next: 0,
                    copy: None,
                    shown: Vec::new(),
                    shown_key: (0, 0, 0),
                    shown_next: 0,
                });
            }
            Err(e) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::warn!(error = %e, "{SWITCH}: no descriptor heap for the sharpen pass"));
                return None;
            }
        }
    }
    pass.as_mut()
}

/// The views of `source` (shader-readable) and `output` (in the unordered
/// access state) in the next slot, and the dispatch.
///
/// # Safety
/// `l` is an open list, the textures are live and kept by it.
unsafe fn dispatch(
    host: &crate::host::Host,
    l: &ID3D12GraphicsCommandList,
    p: &mut Pass,
    source: &ID3D12Resource,
    output: &ID3D12Resource,
    plan: &Plan,
    pipe: &Pipe,
) {
    let slot = p.next % RING;
    p.next = p.next.wrapping_add(1);
    let words = plan.words();
    // SAFETY: the caller's; a views slot no frame in flight reads.
    unsafe {
        let cpu = p.views.GetCPUDescriptorHandleForHeapStart();
        let gpu = p.views.GetGPUDescriptorHandleForHeapStart();
        let at = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu.ptr + ((2 * slot + i) * p.step) as usize,
        };
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: plan.read,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        host.device
            .CreateShaderResourceView(source, Some(&srv), at(0));
        let uav_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: plan.store,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV::default(),
            },
        };
        host.device
            .CreateUnorderedAccessView(output, None, Some(&uav_desc), at(1));
        l.SetDescriptorHeaps(&[Some(p.views.clone())]);
        l.SetComputeRootSignature(&pipe.root);
        l.SetPipelineState(&pipe.pso);
        l.SetComputeRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(
            1,
            D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: gpu.ptr + u64::from(2 * slot * p.step),
            },
        );
        l.Dispatch(plan.groups[0], plan.groups[1], 1);
    }
}

/// A two-plane present of `base` (the scene plane, in D3D12 state `state`)
/// being recorded on `list`: the scene sharpened into a texture of ours, when
/// the switch is on, and the state it is in. `None`: `base` is shown as it is
/// (and DLSS's output is sharpened, if the switch is on). `base` is left in
/// `state`.
pub(crate) fn at_present(
    host: &crate::host::Host,
    list: &crate::host::HostList,
    base: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
    video: bool,
) -> Option<(ID3D12Resource, D3D12_RESOURCE_STATES)> {
    let strength = strength();
    let shown = (strength > 0.0 && at_present_on() && !video && crate::streamline::upscaled_lately().is_some())
        .then(|| sharpen_plane(host, list, base, state, strength))
        .flatten();
    // Once the plane has been sharpened, DLSS's output stays alone until the
    // switch or the amount turns it off: a movie, a menu or a pause (no plane
    // sharpened then) would otherwise hand the first frames after it to the
    // DLSS-output pass, which makes and drops its 3840x2160 copy each time
    // (run of 2026-12-03 00:01, three times in 25 s).
    if shown.is_some() {
        AT_PRESENT.store(true, Relaxed);
    } else if strength <= 0.0 || !at_present_on() {
        AT_PRESENT.store(false, Relaxed);
    }
    shown
}

fn sharpen_plane(
    host: &crate::host::Host,
    list: &crate::host::HostList,
    base: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
    strength: f32,
) -> Option<(ID3D12Resource, D3D12_RESOURCE_STATES)> {
    use crate::host::transition;
    let (uav, read, shown_state) = (
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    );
    // SAFETY: a live texture.
    let desc = unsafe { base.GetDesc() };
    let size = [u32::try_from(desc.Width).ok()?, desc.Height];
    // Ours: the plane's, written by the pass.
    let ours = D3D12_RESOURCE_DESC {
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        Alignment: 0,
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..desc
    };
    let plan = match plan(strength, &ours, uav.0 as u32, size, None) {
        Ok(p) => p,
        Err(Skip::Off) => return None,
        Err(Skip::Unsupported(why)) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(format = desc.Format.0, "{SWITCH}: the presented scene is not sharpened, DLSS's output is: {why}"));
            return None;
        }
    };
    // CAS if asked and made, else NIS.
    let cas = sharpener().then(|| plan.with_cas()).flatten();
    let cas = cas.and_then(|cas| pipe(cas.kind()).map(|made| (cas, made)));
    let (plan, pipe) = match cas {
        Some(cas) => cas,
        None => {
            let pipe = pipe(plan.kind())?;
            (plan, pipe)
        }
    };
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    let p = ready(host, &mut pass)?;
    // The copy of the DLSS output is not needed (a list that used it keeps it).
    p.copy = None;
    let key = (desc.Width, desc.Height, desc.Format.0);
    if p.shown.len() != SHOWN || p.shown_key != key {
        // The old ones live on in the lists that used them until they are reset.
        p.shown.clear();
        p.shown_key = key;
        for _ in 0..SHOWN {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a texture of ours, in the state every pass leaves it in.
            let result = unsafe {
                host.device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &ours,
                    shown_state,
                    None,
                    &mut made,
                )
            };
            match (result, made) {
                (Ok(()), Some(texture)) => p.shown.push(texture),
                (result, _) => {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::warn!(error = ?result.err(), "{SWITCH}: the sharpened plane's texture was not made"));
                    p.shown.clear();
                    return None;
                }
            }
        }
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            textures = SHOWN,
            strength,
            mode = mode_name(plan.kind()),
            "{SWITCH}: sharpening the presented scene plane (after the title's tone mapping, before the interface)"
        );
    }
    let shown = p.shown.get(p.shown_next % SHOWN)?.clone();
    p.shown_next = p.shown_next.wrapping_add(1);
    list.keep(&shown);
    list.keep(base);
    let l = &list.list;
    // (A state that reads in compute shaders as well needs no change.)
    let change = !state.contains(read);
    // SAFETY: an open list; live textures it keeps.
    unsafe {
        let mut before = vec![transition(&shown, shown_state, uav)];
        let mut after = vec![transition(&shown, uav, shown_state)];
        if change {
            before.push(transition(base, state, read));
            after.push(transition(base, read, state));
        }
        l.ResourceBarrier(&before);
        dispatch(host, l, p, base, &shown, &plan, &pipe);
        l.ResourceBarrier(&after);
    }
    Some((shown, shown_state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn texture(format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1920,
            Height: 1080,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        }
    }

    const UAV: u32 = D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32;

    /// The switch's values: numbers in 0..=MAX, clamped; anything else is off.
    #[test]
    fn the_switch_is_a_clamped_float_and_junk_is_off() {
        assert_eq!(parse("0.35"), 0.35);
        assert_eq!(parse(" 1 "), 1.0);
        assert_eq!(parse("2"), 2.0);
        assert_eq!(parse("3"), MAX);
        assert_eq!(parse("-1"), 0.0);
        assert_eq!(parse(""), 0.0);
        assert_eq!(parse("on"), 0.0);
        assert_eq!(parse("NaN"), 0.0);
        assert_eq!(parse("inf"), 0.0);
    }

    /// NIS_Config.h's numbers at the middle of the slider (no extra scaling),
    /// SDR and HDR linear.
    #[test]
    fn the_middle_matches_nis_config() {
        let c = config(0.5, [1920, 1080], [1920, 1080], false).unwrap();
        assert!(close(c.detect_ratio, 2.201_171_9));
        assert!(close(c.detect_thres, 0.0625));
        assert!(close(c.min_contrast_ratio, 2.0));
        assert!(close(c.ratio_norm, 0.125));
        assert!(close(c.contrast_boost, 1.0));
        assert!(close(c.eps, 1.0 / 255.0));
        assert!(close(c.sharp_start_y, 0.45));
        assert!(close(c.sharp_scale_y, 1.0 / 0.45));
        assert!(close(c.sharp_strength_min, 0.4));
        assert!(close(c.sharp_strength_scale, 1.2));
        assert!(close(c.sharp_limit_min, 0.14));
        assert!(close(c.sharp_limit_scale, 0.36));
        assert_eq!(c.scale, [1.0, 1.0]);
        assert!(close(c.src_norm[0], 1.0 / 1920.0) && close(c.dst_norm[1], 1.0 / 1080.0));
        let h = config(0.5, [1920, 1080], [1920, 1080], true).unwrap();
        assert!(close(h.detect_thres, 32.0 / 1024.0));
        assert!(close(h.min_contrast_ratio, 1.5));
        assert!(close(h.ratio_norm, 1.0 / 3.5));
        assert!(close(h.sharp_start_y, 0.3));
        assert!(close(h.sharp_scale_y, 5.0));
        assert!(close(h.sharp_strength_min, 0.4));
        assert!(close(h.sharp_strength_scale, 1.8));
        assert!(close(h.sharp_limit_min, 0.10));
        assert!(close(h.sharp_limit_scale, 0.5));
    }

    /// The ends of the slider: 0 nearly no sharpening, 1 NIS's own most, with
    /// NIS's other scales below and above the middle; out of range clamps.
    #[test]
    fn the_ends_of_the_slider() {
        let lo = config(0.0, [8, 8], [8, 8], false).unwrap();
        assert!(close(lo.sharp_strength_min, 0.0));
        assert!(close(lo.sharp_strength_scale, 0.025));
        assert!(close(lo.sharp_limit_min, 0.1));
        assert!(close(lo.sharp_limit_scale, 0.1));
        let hi = config(1.0, [8, 8], [8, 8], false).unwrap();
        assert!(close(hi.sharp_strength_min, 1.15));
        assert!(close(hi.sharp_strength_scale, 2.725 - 1.15));
        assert!(close(hi.sharp_limit_min, 0.34));
        assert!(close(hi.sharp_limit_scale, 0.875 - 0.34));
        // past 1 the slider goes on, on the same lines, to MAX; above it clamps
        let top = config(MAX, [8, 8], [8, 8], false).unwrap();
        assert!(close(top.sharp_strength_min, 0.4 + 1.5 * 1.25 * 1.2));
        assert!(close(top.sharp_strength_scale, (1.6 + 1.5 * 1.25 * 1.8) - (0.4 + 1.5 * 1.25 * 1.2)));
        assert_eq!(config(7.0, [8, 8], [8, 8], false), Some(top));
        let mut strengths = [0.0, 0.2, 0.35, 0.5, 0.7, 1.0, 1.5, MAX]
            .map(|s| config(s, [8, 8], [8, 8], true).unwrap().sharp_strength_min);
        let sorted = strengths;
        strengths.sort_by(f32::total_cmp);
        assert_eq!(strengths, sorted, "stronger values sharpen more");
        assert_eq!(config(0.5, [0, 8], [8, 8], false), None);
    }

    /// `OCHIN_SHARPENER` names CAS, else NIS; CAS's weight grows evenly to
    /// AMD's most, and only an 8-bit plane gets it.
    #[test]
    fn cas_is_asked_by_name_and_takes_8_bit_planes() {
        assert!(is_cas("cas") && is_cas(" CAS "));
        assert!(!is_cas("nis") && !is_cas(""));
        assert_eq!(cas_peak(0.0), 0.0);
        assert!(close(cas_peak(0.625), -1.0 / 8.0));
        assert!(close(cas_peak(1.0), -1.0 / 5.0));
        // past AMD's most: the gain goes on in a line, the weight stays above -1/4
        assert!(close(cas_peak(1.5), -6.0 / 28.0));
        assert!(close(cas_peak(MAX), -2.0 / 9.0));
        assert!(cas_peak(9.0) > -0.25 && cas_peak(1.1) < cas_peak(1.0));
        let nis = plan(0.5, &texture(DXGI_FORMAT_R8G8B8A8_UNORM), UAV, [1920, 1080], None).unwrap();
        assert_eq!(nis.kind(), 0);
        let cas = nis.with_cas().unwrap();
        assert_eq!((cas.kind(), cas.groups), (KIND_CAS, [240, 135]));
        assert_eq!(cas.words()[..4], [(-0.1f32).to_bits(), 1920, 1080, 0]);
        for other in [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R10G10B10A2_UNORM] {
            assert!(plan(0.5, &texture(other), UAV, [1920, 1080], None).unwrap().with_cas().is_none());
        }
    }

    /// CAS compiles with the system's compiler.
    #[test]
    fn cas_compiles() {
        if let Err((e, messages)) = crate::hlsl::system_compile("CAS sharpen", &cas_source()) {
            panic!("{e}: {messages}");
        }
    }

    /// The words are NIS_Main.hlsl's constant buffer, in its order.
    #[test]
    fn the_words_follow_the_constant_buffer() {
        let c = config(0.5, [1600, 900], [1920, 1080], false).unwrap();
        let w = c.words();
        assert_eq!(w.len(), 28);
        assert_eq!(f32::from_bits(w[0]), c.detect_ratio);
        assert_eq!(f32::from_bits(w[7]), c.sharp_scale_y);
        assert_eq!(f32::from_bits(w[11]), c.sharp_limit_scale);
        assert_eq!(f32::from_bits(w[16]), 1.0 / 1920.0);
        assert_eq!(&w[18..26], &[0, 0, 1600, 900, 0, 0, 1600, 900]);
        // The source's cbuffer has as many members, ending in the two reserved ones.
        let cb = &MAIN[MAIN.find("cbuffer cb").unwrap()..];
        let cb = &cb[..cb.find("};").unwrap()];
        assert_eq!(cb.matches(';').count(), WORDS);
        assert!(cb.trim_end().ends_with("float reserved1;"));
    }

    /// Off records nothing; on, a float output is sharpened in NIS's HDR
    /// linear mode and a UNORM one in SDR, over the output region only.
    #[test]
    fn off_is_not_recorded_and_the_mode_follows_the_format() {
        let float = texture(DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert_eq!(plan(0.0, &float, UAV, [1920, 1080], None), Err(Skip::Off));
        assert_eq!(
            plan(f32::NAN, &float, UAV, [1920, 1080], None),
            Err(Skip::Off)
        );
        let p = plan(0.35, &float, UAV, [1920, 1080], None).unwrap();
        assert!(p.hdr);
        assert_eq!(p.groups, [60, 34]);
        assert_eq!(
            (p.read, p.store),
            (
                DXGI_FORMAT_R16G16B16A16_FLOAT,
                DXGI_FORMAT_R16G16B16A16_FLOAT
            )
        );
        assert!(
            !plan(0.35, &float, UAV, [1920, 1080], Some(false))
                .unwrap()
                .hdr
        );
        let unorm = texture(DXGI_FORMAT_R8G8B8A8_UNORM);
        assert!(!plan(0.35, &unorm, UAV, [1920, 1080], None).unwrap().hdr);
        assert!(
            plan(
                0.35,
                &texture(DXGI_FORMAT_R11G11B10_FLOAT),
                UAV,
                [1920, 1080],
                None
            )
            .unwrap()
            .hdr
        );
        // A region larger than the texture is cut to it.
        assert_eq!(
            plan(1.0, &float, UAV, [4000, 4000], None).unwrap().size,
            [1920, 1080]
        );
    }

    /// Outputs the pass cannot take are left alone.
    #[test]
    fn unsupported_outputs_are_skipped() {
        let float = texture(DXGI_FORMAT_R16G16B16A16_FLOAT);
        let unsupported = |r: Result<Plan, Skip>| matches!(r, Err(Skip::Unsupported(_)));
        assert!(unsupported(plan(0.5, &float, 0x40, [1920, 1080], None)));
        assert!(unsupported(plan(
            0.5,
            &D3D12_RESOURCE_DESC {
                MipLevels: 2,
                ..float
            },
            UAV,
            [1920, 1080],
            None
        )));
        assert!(unsupported(plan(
            0.5,
            &D3D12_RESOURCE_DESC {
                Flags: D3D12_RESOURCE_FLAG_NONE,
                ..float
            },
            UAV,
            [1920, 1080],
            None
        )));
        assert!(unsupported(plan(
            0.5,
            &texture(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
            UAV,
            [1920, 1080],
            None
        )));
        assert!(unsupported(plan(0.5, &float, UAV, [0, 1080], None)));
    }

    /// The source is the SDK's with the header put in, our root signature on
    /// `main`, and sharpening only.
    #[test]
    fn the_source_is_assembled_from_the_sdk() {
        for hdr in [false, true] {
            let s = source(hdr);
            assert!(!s.contains("#include"));
            assert!(s.contains("void NVSharpen(NVU2 blockIdx, NVU threadIdx)"));
            assert!(s.contains(
                "[RootSignature(OCHIN_NIS_RS)]\n[numthreads(NIS_THREAD_GROUP_SIZE, 1, 1)]"
            ));
            assert!(s.starts_with("#define NIS_SCALER 0\n"));
            assert!(s.contains(&format!("#define NIS_HDR_MODE {}\n", u32::from(hdr))));
        }
        assert!(
            SCALER.contains("NVIDIA Image Scaling SDK  - v1.0.3")
                && SCALER.contains("The MIT License")
        );
    }

    /// Both modes compile with the system's compiler (`D3DCompile`, on the
    /// CPU: no card needed), with the root signature in the code.
    #[test]
    fn both_modes_compile() {
        for hdr in [false, true] {
            match crate::hlsl::system_compile("NIS sharpen", &source(hdr)) {
                Ok(code) => assert_eq!(&code[..4], b"DXBC"),
                Err((e, messages)) => panic!("hdr={hdr}: {e}: {messages}"),
            }
        }
    }
}
