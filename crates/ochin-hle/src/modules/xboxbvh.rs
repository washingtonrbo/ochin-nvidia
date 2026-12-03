//! HLE replacement and RT-off stub for `XboxBvhBuilder.dll`.
//!
//! When hardware RT-core raytracing is enabled (`OCHIN_HW_RT=1`), `module()`
//! is registered in `modules::all()`, intercepting all 12 C++ exports and
//! forwarding BLAS/TLAS prebuild, build, rehydrate, and copy operations
//! directly to `ochin_gpu::hwrt` (native host DXR 1.1).
//!
//! When ray tracing is off (`!OCHIN_HW_RT && !OCHIN_BVH_BUILDER &&
//! !OCHIN_RAYS`, and `OCHIN_BVH_STUB != 0`), [`Interpose`] stubs the 8 GPU
//! build/copy/rehydrate/validate imports as no-ops while leaving `ctor`,
//! `dtor`, `Set64BitMortonCodes`, and
//! `GetRaytracingAccelerationStructurePrebuildInfo` on the title's DLL so
//! prebuild queries succeed without dispatching wasted BVH builds.
//!
//! Ported from Leslie-d-a/VIctory-NVIDIA-HWRT 61e389e0 (original by
//! dakisback2/VIctory-Nvidia-Linux ecc49d5b, GPL-3.0) and
//! readmet3xt-lab/foxhound #418 / HUAXIANs/VIctory-RTX v3.1.0 /
//! Androtim/MiniVI #401 (GPL-3.0).

use std::ffi::c_void;
use std::sync::OnceLock;

use ochin_gpu::hwrt::{
    XboxBatchedBuildDesc2, XboxBuildDesc, XboxBuildInputs, XboxPostbuildDesc, XboxPrebuildInfo,
};
use ochin_gpu::object::{HRESULT, Object, S_OK};
use ochin_loader::{ImportResolver, Provenance, Resolution};
use ochin_pe::ImportSymbol;

type This = *const Object;

use crate::{HleExport, HleModule};

/// `XboxBvhBuilder::XboxBvhBuilder(ID3D12Device11*, bool)`.
/// Object size in `XboxBvhBuilder.dll` is 24 bytes (`[usize; 3]`).
/// MSVC x64 constructor ABI returns `this`.
extern "system" fn ctor(
    this: *mut [usize; 3],
    _device: This,
    rehydrate_only: bool,
) -> *mut [usize; 3] {
    if !this.is_null() {
        // SAFETY: title allocates the 24-byte XboxBvhBuilder object.
        unsafe { *this = [0, 0, 0] };
    }
    tracing::info!(rehydrate_only, "HLE XboxBvhBuilder constructed (hardware DXR 1.1)");
    this
}

/// `XboxBvhBuilder::~XboxBvhBuilder()`.
extern "system" fn dtor(this: *mut [usize; 3]) {
    if !this.is_null() {
        // SAFETY: title's 24-byte XboxBvhBuilder object.
        unsafe { *this = [0, 0, 0] };
    }
}

/// `XboxBvhBuilder::Set64BitMortonCodes(bool)`.
extern "system" fn set_64bit_morton(_this: *mut c_void, _enable: bool) {}

/// `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo(...)`.
extern "system" fn get_prebuild_info(
    _this: *mut c_void,
    inputs: *const XboxBuildInputs,
    stream_desc: *const u8,
    out: *mut XboxPrebuildInfo,
) {
    ochin_gpu::hwrt::prebuild_info(inputs, stream_desc, out);
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructure(...)`.
extern "system" fn build_single(
    _this: *mut c_void,
    list: This,
    desc: *const XboxBuildDesc,
    num_postbuild: u32,
    postbuild: *const XboxPostbuildDesc,
) {
    ochin_gpu::hwrt::build_single(list, desc, num_postbuild, postbuild);
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X(...)`.
extern "system" fn build_batched2(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBatchedBuildDesc2,
) {
    ochin_gpu::hwrt::build_batched2(list, num_descs, descs);
}

/// `XboxBvhBuilder::CopyRaytracingAccelerationStructure(...)`.
extern "system" fn copy_as(
    _this: *mut c_void,
    list: This,
    dest_va: u64,
    src_va: u64,
    mode: u32,
) {
    ochin_gpu::hwrt::copy_as(list, dest_va, src_va, mode);
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X(...)`.
extern "system" fn rehydrate_batched2(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBuildDesc,
    src_vas: *const u64,
) -> HRESULT {
    ochin_gpu::hwrt::rehydrate_batched2(list, num_descs, descs, src_vas)
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatchedX(...)`.
extern "system" fn rehydrate_batched(
    _this: *mut c_void,
    list: This,
    num_descs: u32,
    descs: *const XboxBuildDesc,
) -> HRESULT {
    ochin_gpu::hwrt::rehydrate_batched2(list, num_descs, descs, std::ptr::null())
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureX(...)`.
extern "system" fn rehydrate_cpu(
    _this: *mut c_void,
    _device: This,
    _desc: *const XboxBuildDesc,
) -> HRESULT {
    S_OK
}

/// `XboxBvhBuilder::ValidateRehydrateAccelerationStructureBuildDesc(...)`.
extern "system" fn validate_rehydrate(_this: *mut c_void, _desc: *const XboxBuildDesc) -> HRESULT {
    S_OK
}

/// `XboxBvhBuilder::CpuValidateResultX(...)`.
extern "system" fn cpu_validate(_this: *mut c_void, _list: This, _desc: *const XboxBuildDesc) {}

extern "system" fn stub_build_single(
    _this: *mut c_void,
    _list: This,
    _desc: *const XboxBuildDesc,
    _num_postbuild: u32,
    _postbuild: *const XboxPostbuildDesc,
) {
}

extern "system" fn stub_build_batched2(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBatchedBuildDesc2,
) {
}

extern "system" fn stub_copy_as(
    _this: *mut c_void,
    _list: This,
    _dest_va: u64,
    _src_va: u64,
    _mode: u32,
) {
}

extern "system" fn stub_rehydrate_batched2(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBuildDesc,
    _src_vas: *const u64,
) -> HRESULT {
    S_OK
}

extern "system" fn stub_rehydrate_batched(
    _this: *mut c_void,
    _list: This,
    _num_descs: u32,
    _descs: *const XboxBuildDesc,
) -> HRESULT {
    S_OK
}

/// Pure policy for [`stub()`]: active by default (`OCHIN_BVH_STUB != 0`)
/// only when all ray-tracing paths (`OCHIN_HW_RT`, `OCHIN_BVH_BUILDER`,
/// `OCHIN_RAYS`) are off.
pub fn stub_requested(bvh_stub: Option<&str>, hwrt: bool, bvh_builder: bool, rays: bool) -> bool {
    !hwrt && !bvh_builder && !rays && bvh_stub.is_none_or(|v| v.trim() != "0")
}

/// Whether the RT-off `XboxBvhBuilder.dll` stub ([`Interpose`]) is active for
/// this process (`OCHIN_BVH_STUB`, default on unless `"0"`).
pub fn stub() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = stub_requested(
            std::env::var("OCHIN_BVH_STUB").ok().as_deref(),
            ochin_gpu::hwrt::requested(),
            std::env::var_os("OCHIN_BVH_BUILDER").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "1")),
            std::env::var_os("OCHIN_RAYS").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "1")),
        );
        if on {
            tracing::info!("XboxBvhBuilder: RT-off BVH build/rehydrate stub active (OCHIN_BVH_STUB=0 to disable)");
        }
        on
    })
}

fn stub_export(name: &str) -> Option<usize> {
    match name {
        "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@IPEBUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC@@@Z" => {
            Some(stub_build_single as *const () as usize)
        }
        "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z" => {
            Some(stub_build_batched2 as *const () as usize)
        }
        "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z" => {
            Some(stub_copy_as as *const () as usize)
        }
        "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z" => {
            Some(stub_rehydrate_batched2 as *const () as usize)
        }
        "?RehydrateRaytracingAccelerationStructureBatchedX@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z" => {
            Some(stub_rehydrate_batched as *const () as usize)
        }
        "?RehydrateRaytracingAccelerationStructureX@XboxBvhBuilder@@QEAAJPEAUID3D12Device11@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z" => {
            Some(rehydrate_cpu as *const () as usize)
        }
        "?ValidateRehydrateAccelerationStructureBuildDesc@XboxBvhBuilder@@QEAAJPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z" => {
            Some(validate_rehydrate as *const () as usize)
        }
        "?CpuValidateResultX@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z" => {
            Some(cpu_validate as *const () as usize)
        }
        _ => None,
    }
}

fn resolve_with(inner: &dyn ImportResolver, dll: &str, symbol: &ImportSymbol, stub_enabled: bool) -> Resolution {
    let found = inner.resolve(dll, symbol);
    if !stub_enabled || !dll.eq_ignore_ascii_case("xboxbvhbuilder.dll") {
        return found;
    }
    match (&found, symbol) {
        (&Resolution::Found { .. }, ImportSymbol::Name { name, .. }) => match stub_export(name) {
            Some(address) => {
                tracing::info!(name, "XboxBvhBuilder: stubbing RT-off export");
                Resolution::Found { address, provenance: Provenance::Hle }
            }
            None => found,
        },
        _ => found,
    }
}

/// Stubs the 8 GPU BVH build/copy/rehydrate/validate imports from
/// `XboxBvhBuilder.dll` when RT is off ([`stub()`]), leaving constructor,
/// destructor, `Set64BitMortonCodes`, and
/// `GetRaytracingAccelerationStructurePrebuildInfo` bound through `inner`.
pub struct Interpose<'a> {
    pub inner: &'a dyn ImportResolver,
}

impl ImportResolver for Interpose<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        resolve_with(self.inner, dll, symbol, stub())
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "xboxbvh",
        dlls: &["xboxbvhbuilder.dll"],
        exports: vec![
            HleExport {
                name: "??0XboxBvhBuilder@@QEAA@PEAUID3D12Device11@@_N@Z",
                address: ctor as *const () as usize,
            },
            HleExport {
                name: "??1XboxBvhBuilder@@QEAA@XZ",
                address: dtor as *const () as usize,
            },
            HleExport {
                name: "?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z",
                address: set_64bit_morton as *const () as usize,
            },
            HleExport {
                name: "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@QEAAXPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS@@PEBUD3D12XBOX_XDXR_STREAM_DESC@@PEAUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO@@@Z",
                address: get_prebuild_info as *const () as usize,
            },
            HleExport {
                name: "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@IPEBUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC@@@Z",
                address: build_single as *const () as usize,
            },
            HleExport {
                name: "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z",
                address: build_batched2 as *const () as usize,
            },
            HleExport {
                name: "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z",
                address: copy_as as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z",
                address: rehydrate_batched2 as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureBatchedX@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: rehydrate_batched as *const () as usize,
            },
            HleExport {
                name: "?RehydrateRaytracingAccelerationStructureX@XboxBvhBuilder@@QEAAJPEAUID3D12Device11@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: rehydrate_cpu as *const () as usize,
            },
            HleExport {
                name: "?ValidateRehydrateAccelerationStructureBuildDesc@XboxBvhBuilder@@QEAAJPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: validate_rehydrate as *const () as usize,
            },
            HleExport {
                name: "?CpuValidateResultX@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@PEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@@Z",
                address: cpu_validate as *const () as usize,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_disabled_whenever_any_rt_flag_is_set_or_kill_switch_zero() {
        assert!(stub_requested(None, false, false, false));
        assert!(stub_requested(Some("1"), false, false, false));
        assert!(!stub_requested(Some("0"), false, false, false));
        assert!(!stub_requested(Some(" 0 "), false, false, false));
        assert!(!stub_requested(None, true, false, false));
        assert!(!stub_requested(None, false, true, false));
        assert!(!stub_requested(None, false, false, true));
        assert!(!stub_requested(Some("1"), true, false, false));
        assert!(!stub_requested(Some("1"), false, true, false));
        assert!(!stub_requested(Some("1"), false, false, true));
    }

    #[test]
    fn interpose_stubs_eight_bvh_exports_and_leaves_ctor_and_prebuild_to_title() {
        struct TitleStub;
        impl ImportResolver for TitleStub {
            fn resolve(&self, _dll: &str, _symbol: &ImportSymbol) -> Resolution {
                Resolution::Found { address: 0xDEAD_BEEF, provenance: Provenance::Title }
            }
        }

        let m = module();
        let mut stubbed_count = 0usize;
        let mut title_kept_count = 0usize;
        for export in &m.exports {
            let sym = ImportSymbol::Name { name: export.name.to_owned(), hint: 0 };
            let off_res = resolve_with(&TitleStub, "XboxBvhBuilder.dll", &sym, false);
            assert_eq!(off_res, Resolution::Found { address: 0xDEAD_BEEF, provenance: Provenance::Title });

            let on_res = resolve_with(&TitleStub, "XboxBvhBuilder.dll", &sym, true);
            if export.name.contains("XboxBvhBuilder@@QEAA@")
                || export.name.contains("Set64BitMortonCodes")
                || export.name.contains("GetRaytracingAccelerationStructurePrebuildInfo")
            {
                assert_eq!(on_res, Resolution::Found { address: 0xDEAD_BEEF, provenance: Provenance::Title }, "expected title DLL kept for {}", export.name);
                title_kept_count += 1;
            } else {
                match on_res {
                    Resolution::Found { address, provenance } => {
                        assert_eq!(provenance, Provenance::Hle, "expected HLE stub for {}", export.name);
                        assert_ne!(address, 0);
                        assert_ne!(address, 0xDEAD_BEEF);
                    }
                    other => panic!("unexpected resolution for {}: {other:?}", export.name),
                }
                stubbed_count += 1;
            }
        }
        assert_eq!(title_kept_count, 4);
        assert_eq!(stubbed_count, 8);

        let sym = ImportSymbol::Name { name: "Foo".to_owned(), hint: 0 };
        assert_eq!(
            resolve_with(&TitleStub, "other.dll", &sym, true),
            Resolution::Found { address: 0xDEAD_BEEF, provenance: Provenance::Title }
        );
    }
}
