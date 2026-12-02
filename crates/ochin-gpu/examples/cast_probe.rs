//! Can one texture be written as R32_UINT (unordered access) and read as
//! R9G9B9E5_SHAREDEXP (shader resource), as the title does with the memory of
//! its HDR lighting textures? Without `OCHIN_ALIAS_SHARE=1`,
//! `texture::alias` keeps two host textures and copies the bits across
//! (2.0 ms of card time a frame, measured by the change's author on an RTX
//! 5080); one texture with both formats castable needs no copy
//! (`resource::alias_share`).
//!
//!     cargo run -p ochin-gpu --example cast_probe
//!
//! For each way of making the texture (`R32_UINT` with `R9G9B9E5_SHAREDEXP`
//! castable, `R32_TYPELESS` with it castable, `R9G9B9E5_SHAREDEXP` with
//! `R32_UINT` castable): whether the host makes it, and if so, whether known
//! words written through the R32_UINT view read back through the
//! R9G9B9E5_SHAREDEXP view as their exact values (`Load`) and filter
//! between neighbours (`SampleLevel`). `DEBUG=1`: the D3D12 debug layer's
//! messages too (with the Graphics Tools installed). The adapter is the
//! first whose name holds `OCHIN_ADAPTER` (default: "NVIDIA").
//!
//! The change's author ran it under the debug layer on an RTX 5080 (driver
//! 621.40): the texture, both views and legacy barriers on it were valid.
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, PCSTR, s};

const SIDE: u32 = 16;
const TEXELS: usize = (SIDE * SIDE) as usize;

const SRC: &str = r#"
#define RS "DescriptorTable(UAV(u0)), DescriptorTable(SRV(t0)), SRV(t1), UAV(u1), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)"
RWTexture2D<uint> packed : register(u0);
Texture2D<float3> hdr : register(t0);
StructuredBuffer<uint> words : register(t1);
RWStructuredBuffer<float4> outb : register(u1);
SamplerState linear_clamp : register(s0);
[RootSignature(RS)] [numthreads(16, 16, 1)]
void write_words(uint3 id : SV_DispatchThreadID) { packed[id.xy] = words[id.y * 16 + id.x]; }
[RootSignature(RS)] [numthreads(16, 16, 1)]
void read_hdr(uint3 id : SV_DispatchThreadID) {
    uint i = id.y * 16 + id.x;
    outb[i] = float4(hdr.Load(int3(id.xy, 0)), 0);
    // Halfway between this texel and the next one to the right.
    outb[256 + i] = float4(hdr.SampleLevel(linear_clamp, float2((id.x + 1.0) / 16.0, (id.y + 0.5) / 16.0), 0), 0);
}
"#;

fn compile(entry: PCSTR) -> Vec<u8> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    unsafe {
        let r = D3DCompile(SRC.as_ptr().cast(), SRC.len(), s!("cast_probe"), None, None, entry, s!("cs_5_1"), 0, 0, &mut code, Some(&mut errors));
        if r.is_err() {
            let e = errors.unwrap();
            panic!("{}", String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())));
        }
        let c = code.unwrap();
        std::slice::from_raw_parts(c.GetBufferPointer().cast::<u8>(), c.GetBufferSize()).to_vec()
    }
}

/// The colour an R9G9B9E5_SHAREDEXP word holds: each 9-bit mantissa times 2^(exponent - 15 - 9).
fn decode(word: u32) -> [f32; 3] {
    let scale = 2f32.powi((word >> 27) as i32 - 24);
    [word & 511, (word >> 9) & 511, (word >> 18) & 511].map(|m| m as f32 * scale)
}

/// Known words: exponents across the range (bright and dark), mantissas spread.
fn words() -> Vec<u32> {
    let mut x: u32 = 0x1234_5678;
    (0..TEXELS)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let e = 8 + (x >> 28) % 22; // 2^-16 .. 2^5 times the mantissa
            let (r, g, b) = ((x >> 1) & 511, (x >> 10) & 511, (x >> 19) & 511);
            r | (g << 9) | (b << 18) | (e << 27)
        })
        .collect()
}

fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
    let mut r: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            },
            state,
            None,
            &mut r,
        )?;
    }
    Ok(r.unwrap())
}

fn transition(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    }
}

fn print_messages(device: &ID3D12Device) {
    let Ok(queue) = device.cast::<ID3D12InfoQueue>() else { return };
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let mut len = 0usize;
            let _ = queue.GetMessage(i, None, &mut len);
            let mut bytes = vec![0u8; len];
            let m = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if queue.GetMessage(i, Some(m), &mut len).is_ok() {
                println!("    debug layer: {}", std::ffi::CStr::from_ptr((*m).pDescription.cast()).to_string_lossy());
            }
        }
        queue.ClearStoredMessages();
    }
}

struct Way {
    name: &'static str,
    base: DXGI_FORMAT,
    castable: &'static [DXGI_FORMAT],
}

fn main() -> windows::core::Result<()> {
    unsafe {
        if std::env::var_os("DEBUG").is_some() {
            let mut debug: Option<ID3D12Debug> = None;
            if D3D12GetDebugInterface(&mut debug).is_ok()
                && let Some(d) = debug
            {
                d.EnableDebugLayer();
                println!("debug layer on");
            }
        }
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let mut device: Option<ID3D12Device> = None;
        let wanted = std::env::var("OCHIN_ADAPTER").unwrap_or_else(|_| "NVIDIA".to_owned());
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let name = String::from_utf16_lossy(&adapter.GetDesc1()?.Description);
            if name.contains(wanted.as_str()) {
                println!("adapter {}", name.trim_end_matches('\0'));
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
                break;
            }
        }
        let device = device.expect("an adapter whose name holds OCHIN_ADAPTER");
        let mut o3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        let mut o12 = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, (&raw mut o3).cast(), size_of_val(&o3) as u32)?;
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, (&raw mut o12).cast(), size_of_val(&o12) as u32)?;
        println!(
            "casting fully typed formats: {}, relaxed format casting: {}, enhanced barriers: {}",
            o3.CastingFullyTypedFormatSupported.as_bool(),
            o12.RelaxedFormatCastingSupported.as_bool(),
            o12.EnhancedBarriersSupported.as_bool()
        );
        for format in [DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_FORMAT_R32_UINT] {
            let mut f = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
            device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut f).cast(), size_of_val(&f) as u32)?;
            println!("format {}: support1 {:#x}, support2 {:#x}", format.0, f.Support1.0, f.Support2.0);
        }
        print_messages(&device);

        let device10: ID3D12Device10 = device.cast()?;
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
        let write_code = compile(s!("write_words"));
        let read_code = compile(s!("read_hdr"));
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &write_code)?;
        let pso = |code: &[u8]| -> windows::core::Result<ID3D12PipelineState> {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
        };
        let (write_pso, read_pso) = (pso(&write_code)?, pso(&read_code)?);

        let words = words();
        let upload = buffer(&device, D3D12_HEAP_TYPE_UPLOAD, (TEXELS * 4) as u64, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
        {
            let mut p = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut p))?;
            std::ptr::copy_nonoverlapping(words.as_ptr(), p.cast::<u32>(), TEXELS);
            upload.Unmap(0, None);
        }
        let out_bytes = (2 * TEXELS * 16) as u64;

        let ways = [
            Way { name: "R32_UINT, R9G9B9E5_SHAREDEXP castable", base: DXGI_FORMAT_R32_UINT, castable: &[DXGI_FORMAT_R9G9B9E5_SHAREDEXP] },
            Way { name: "R32_TYPELESS, R32_UINT and R9G9B9E5_SHAREDEXP castable", base: DXGI_FORMAT_R32_TYPELESS, castable: &[DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R9G9B9E5_SHAREDEXP] },
            Way { name: "R9G9B9E5_SHAREDEXP, R32_UINT castable", base: DXGI_FORMAT_R9G9B9E5_SHAREDEXP, castable: &[DXGI_FORMAT_R32_UINT] },
        ];
        for (way, legacy) in ways.iter().flat_map(|w| [(w, false), (w, true)]) {
            println!("\n== {}, {}", way.name, if legacy { "made in the common layout, legacy barriers" } else { "enhanced barriers" });
            let desc = D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: way.base,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut made_out: Option<ID3D12Resource> = None;
            let made = device10.CreateCommittedResource3::<Option<&ID3D12ProtectedResourceSession>, ID3D12Resource>(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                if legacy { D3D12_BARRIER_LAYOUT_COMMON } else { D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS },
                None,
                None,
                Some(way.castable),
                &mut made_out,
            )
            .map(|()| made_out.unwrap());
            print_messages(&device);
            let texture = match made {
                Ok(t) => {
                    println!("  made");
                    t
                }
                Err(e) => {
                    println!("  refused: {e}");
                    continue;
                }
            };
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateUnorderedAccessView(
                &texture,
                None,
                Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_UINT,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                }),
                cpu,
            );
            device.CreateShaderResourceView(
                &texture,
                Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
                }),
                D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + step },
            );
            print_messages(&device);

            // (Promoted to unordered access by its first use.)
            let out = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, out_bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON)?;
            let back = buffer(&device, D3D12_HEAP_TYPE_READBACK, out_bytes, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList7 = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetComputeRootDescriptorTable(0, heap.GetGPUDescriptorHandleForHeapStart());
            list.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(3, out.GetGPUVirtualAddress());
            if legacy {
                // Made in the common layout, which is the common state.
                list.ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            }
            list.SetPipelineState(&write_pso);
            list.Dispatch(1, 1, 1);
            // Written through the one view, read through the other.
            if legacy {
                list.ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            } else {
                let tb = D3D12_TEXTURE_BARRIER {
                    SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
                    SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
                    AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
                    AccessAfter: D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
                    LayoutBefore: D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
                    LayoutAfter: D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
                    pResource: std::mem::transmute_copy(&texture),
                    Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: 0xffff_ffff, ..Default::default() },
                    Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
                };
                list.Barrier(&[D3D12_BARRIER_GROUP {
                    Type: D3D12_BARRIER_TYPE_TEXTURE,
                    NumBarriers: 1,
                    Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: &tb },
                }]);
            }
            list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: heap.GetGPUDescriptorHandleForHeapStart().ptr + step as u64 });
            list.SetPipelineState(&read_pso);
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(&[transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyResource(&back, &out);
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            queue.Signal(&fence, 1)?;
            let event = CreateEventW(None, false, false, None)?;
            fence.SetEventOnCompletion(1, event)?;
            WaitForSingleObject(event, INFINITE);
            print_messages(&device);
            if let Err(e) = device.GetDeviceRemovedReason() {
                println!("  device removed: {e}");
                return Ok(());
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p))?;
            let got = std::slice::from_raw_parts(p.cast::<[f32; 4]>(), 2 * TEXELS);
            let (mut exact, mut filtered, mut worst) = (0, 0, 0f32);
            for i in 0..TEXELS {
                let want = decode(words[i]);
                if (0..3).all(|c| got[i][c] == want[c]) {
                    exact += 1;
                } else if i < 3 || exact == 0 && i < 8 {
                    println!("  texel {i}: word {:#010x} want {want:?} got {:?}", words[i], &got[i][..3]);
                }
                if i % SIDE as usize != SIDE as usize - 1 {
                    let next = decode(words[i + 1]);
                    let half: Vec<f32> = (0..3).map(|c| (want[c] + next[c]) / 2.0).collect();
                    let err = (0..3)
                        .map(|c| (got[TEXELS + i][c] - half[c]).abs() / half[c].abs().max(want[c].abs().max(next[c].abs()) * 1e-3).max(1e-30))
                        .fold(0f32, f32::max);
                    worst = worst.max(err);
                    if err < 1e-2 {
                        filtered += 1;
                    }
                }
            }
            back.Unmap(0, None);
            println!("  Load exact: {exact} of {TEXELS}; filtered halfway within 1%: {filtered} of {}; worst relative error {worst:.2e}", TEXELS - SIDE as usize);
        }
    }
    Ok(())
}
