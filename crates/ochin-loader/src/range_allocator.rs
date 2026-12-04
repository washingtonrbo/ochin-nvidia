//! The title's 16-bit-indexed range allocator (array at +0x908f020, slots
//! at +0x908eff0; game_scarlett_master.exe 1.0.2.1, image offsets): two
//! load-time patches for the long-session hang and -1 link crash.
//!
//! - +0xbc0380 checks a slot's A/B sizes without holding the allocator's
//!   recursive lock (+0x76b8e70, taken via +0x4b40 and released via
//!   +0x4d9dab0), then calls slot_free_a/slot_alloc_a (+0xbc04d0/+0xbc0530)
//!   and slot_free_b/slot_alloc_b (+0xbc05b0/+0xbc0670), each locking and
//!   unlocking around itself, and tail-calls +0xbc0750 (which also reads the
//!   slot before locking). Two workers racing on the same slot can both fail
//!   the size check and overwrite a live node in place, breaking the doubly
//!   linked lists into a cycle (watchdog hang at +0x2215c35) or a dangling -1
//!   link. Wrapping +0xbc0380 with +0x76b8e70 holds the lock across the whole
//!   sequence.
//! - +0xad52d0 (`is_free_node`) checks `cx >= [+0x908f02e]` and
//!   `cx != [+0x908f030]` and `cx != [+0x908f032]`, so 0xffff (-1) passes.
//!   Changing `je` (0x74) at +0xad52e2 to `jbe` (0x76) makes any index
//!   `>= [+0x908f030]` return false.

#[cfg(windows)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(any(windows, test))]
struct Site {
    #[cfg(windows)]
    at: usize,
    bytes: &'static [u8],
}

/// `sub_140BC0380`: slot ensure/resize entry point, 15-byte prologue (no
/// RIP-relative instructions).
#[cfg(windows)]
const SLOT_ENSURE: usize = 0xbc_0380;
#[cfg(windows)]
const SLOT_ENSURE_PROLOGUE: [u8; 15] = [
    0x56, // push rsi
    0x57, // push rdi
    0x55, // push rbp
    0x53, // push rbx
    0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28
    0x41, 0x8b, 0x68, 0x04, // mov ebp, dword ptr [r8+4]
    0x4c, 0x89, 0xc7, // mov rdi, r8
];

/// Recursive `sysCriticalSectionToken` guarding the range allocator and its
/// lock/unlock helpers.
#[cfg(windows)]
const LOCK_OBJ: usize = 0x76b_8e70;
#[cfg(windows)]
const LOCK_FN: usize = 0x4b40;
#[cfg(windows)]
const UNLOCK_FN: usize = 0x4d9_dab0;

/// `cmp word ptr [rip+0x85b9d4e], cx; je +0xa` inside `is_free_node`
/// (`0x140AD52D0`).
#[cfg(any(windows, test))]
const IS_FREE_NODE_HEAD_A: Site = Site {
    #[cfg(windows)]
    at: 0xad_52db,
    bytes: &[0x66, 0x39, 0x0d, 0x4e, 0x9d, 0x5b, 0x08, 0x74, 0x0a],
};
#[cfg(any(windows, test))]
const IS_FREE_NODE_HEAD_A_FIXED: [u8; 9] =
    [0x66, 0x39, 0x0d, 0x4e, 0x9d, 0x5b, 0x08, 0x76, 0x0a];

#[cfg(windows)]
type SlotEnsureFn = unsafe extern "system" fn(usize, u32, usize) -> usize;
#[cfg(windows)]
type LockFn = unsafe extern "system" fn(usize);

#[cfg(windows)]
static BASE: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn wrapped_slot_ensure(this: usize, size: u32, slot: usize) -> usize {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: `BASE` and `TRAMPOLINE` are initialized before the hook is
    // installed, and the target addresses were verified against the title image.
    unsafe {
        let lock: LockFn = std::mem::transmute(base + LOCK_FN);
        let unlock: LockFn = std::mem::transmute(base + UNLOCK_FN);
        let orig: SlotEnsureFn = std::mem::transmute(TRAMPOLINE.load(Ordering::Relaxed));
        let lock_obj = base + LOCK_OBJ;
        lock(lock_obj);
        let ret = orig(this, size, slot);
        unlock(lock_obj);
        ret
    }
}

#[cfg(any(windows, test))]
fn jump_bytes(to: usize) -> [u8; 14] {
    let mut j = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    j[6..].copy_from_slice(&(to as u64).to_le_bytes());
    j
}

#[cfg(windows)]
enum PatchResult {
    Done,
    Differs,
    Failed(&'static str),
}

#[cfg(windows)]
unsafe fn write_site(base: usize, size: usize, site: &Site, replacement: &[u8]) -> PatchResult {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    if site.bytes.len() != replacement.len() {
        return PatchResult::Failed("replacement length mismatch");
    }
    if site.at.checked_add(site.bytes.len()).is_none_or(|end| end > size) {
        return PatchResult::Failed("outside the image");
    }

    let at = base + site.at;
    // SAFETY: inside the mapped image (checked above); no title code runs yet.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, site.bytes.len()) };
    if found != site.bytes {
        return PatchResult::Differs;
    }

    let mut old = 0;
    // SAFETY: `at` is within the mapped image and no title code runs yet.
    unsafe {
        if VirtualProtect(at as *const _, replacement.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return PatchResult::Failed("VirtualProtect failed");
        }
        std::ptr::copy_nonoverlapping(replacement.as_ptr(), at as *mut u8, replacement.len());
        let mut ignored = 0;
        VirtualProtect(at as *const _, replacement.len(), old, &mut ignored);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, replacement.len());
    }
    PatchResult::Done
}

#[cfg(windows)]
unsafe fn hook_slot_ensure(base: usize, size: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    if SLOT_ENSURE.checked_add(SLOT_ENSURE_PROLOGUE.len()).is_none_or(|end| end > size)
        || LOCK_OBJ.checked_add(32).is_none_or(|end| end > size)
        || LOCK_FN.checked_add(16).is_none_or(|end| end > size)
        || UNLOCK_FN.checked_add(16).is_none_or(|end| end > size)
    {
        return;
    }

    let at = base + SLOT_ENSURE;
    // SAFETY: inside the mapped image (checked above); nothing runs yet.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, SLOT_ENSURE_PROLOGUE.len()) };
    if found != SLOT_ENSURE_PROLOGUE {
        tracing::warn!(
            site = format_args!("{:#x}", SLOT_ENSURE),
            "range allocator: slot ensure not hooked, unexpected bytes (another build?)"
        );
        return;
    }

    // SAFETY: fresh RWX page for the displaced prologue + jump back.
    let trampoline = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            64,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_EXECUTE_READWRITE,
        )
    }
    .cast::<u8>();
    if trampoline.is_null() {
        tracing::warn!("range allocator: VirtualAlloc for trampoline failed");
        return;
    }

    // SAFETY: `trampoline` is a 64-byte RWX allocation we own exclusively.
    unsafe {
        std::ptr::copy_nonoverlapping(
            SLOT_ENSURE_PROLOGUE.as_ptr(),
            trampoline,
            SLOT_ENSURE_PROLOGUE.len(),
        );
        let back = jump_bytes(at + SLOT_ENSURE_PROLOGUE.len());
        std::ptr::copy_nonoverlapping(
            back.as_ptr(),
            trampoline.add(SLOT_ENSURE_PROLOGUE.len()),
            back.len(),
        );
        FlushInstructionCache(
            GetCurrentProcess(),
            trampoline as *const _,
            SLOT_ENSURE_PROLOGUE.len() + back.len(),
        );
    }

    BASE.store(base, Ordering::Relaxed);
    TRAMPOLINE.store(trampoline as usize, Ordering::Relaxed);

    let mut patch = [0x90u8; SLOT_ENSURE_PROLOGUE.len()];
    patch[..14].copy_from_slice(&jump_bytes(
        wrapped_slot_ensure as SlotEnsureFn as usize,
    ));

    let mut old = 0;
    // SAFETY: `at` is within the mapped image and nothing runs yet.
    unsafe {
        if VirtualProtect(
            at as *const _,
            patch.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        ) == 0
        {
            tracing::warn!("range allocator: VirtualProtect failed for slot ensure hook");
            return;
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), at as *mut u8, patch.len());
        let mut ignored = 0;
        VirtualProtect(at as *const _, patch.len(), old, &mut ignored);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, patch.len());
    }
    tracing::info!(
        site = format_args!("{:#x}", SLOT_ENSURE),
        "range allocator: slot ensure wrapped with lock"
    );
}

#[cfg(windows)]
unsafe fn patch_is_free_node(base: usize, size: usize) {
    // SAFETY: caller's promise.
    let done = unsafe {
        write_site(base, size, &IS_FREE_NODE_HEAD_A, &IS_FREE_NODE_HEAD_A_FIXED)
    };
    let offset = format!("{:#x}", IS_FREE_NODE_HEAD_A.at);
    match done {
        PatchResult::Done => {
            tracing::info!(site = %offset, "range allocator: is_free_node sentinel check patched");
        }
        PatchResult::Differs => {
            tracing::warn!(
                site = %offset,
                "range allocator: is_free_node not patched, unexpected bytes (another build?)"
            );
        }
        PatchResult::Failed(why) => {
            tracing::warn!(site = %offset, why, "range allocator: is_free_node not patched");
        }
    }
}

/// Applies the range-allocator race and sentinel fixes to the title image.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize) {
    // SAFETY: caller's promise.
    unsafe {
        hook_slot_ensure(base, size);
        patch_is_free_node(base, size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_free_node_patch_only_changes_je_to_jbe() {
        assert_eq!(IS_FREE_NODE_HEAD_A.bytes.len(), IS_FREE_NODE_HEAD_A_FIXED.len());
        assert_eq!(&IS_FREE_NODE_HEAD_A.bytes[..7], &IS_FREE_NODE_HEAD_A_FIXED[..7]);
        assert_eq!(IS_FREE_NODE_HEAD_A.bytes[7], 0x74);
        assert_eq!(IS_FREE_NODE_HEAD_A_FIXED[7], 0x76);
        assert_eq!(IS_FREE_NODE_HEAD_A.bytes[8], IS_FREE_NODE_HEAD_A_FIXED[8]);
    }

    #[test]
    fn jump_bytes_encodes_rip_indirect_jump() {
        let addr = 0x0000_7ff6_1234_5678usize;
        let j = jump_bytes(addr);
        assert_eq!(&j[..6], &[0xff, 0x25, 0, 0, 0, 0]);
        assert_eq!(&j[6..], &(addr as u64).to_le_bytes());
    }
}
