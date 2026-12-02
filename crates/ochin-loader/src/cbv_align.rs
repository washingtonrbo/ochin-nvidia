//! The title's constant buffers placed at 256 bytes (`OCHIN_CBV_ALIGN`,
//! experimental, off by default; only with `OCHIN_HEAP_TWIN=1`).
//!
//! The console places constant buffers at 16 bytes, the PC at 256. A view of
//! a constant buffer at 16 bytes cannot be a host view of the same memory, so
//! every draw's table that holds one is made afresh with its constants copied
//! to aligned upload memory: by the change's author's count (RTX 5080 /
//! i9-13900K), 12,749 of 13,525 tables made afresh a frame held one. Here the
//! places in the title's code that give its allocators their alignment are
//! changed before any of its code runs, so that its constant buffers start on
//! 256 bytes, and `ochin-gpu` binds those in the graphics heap's twin where
//! the title wrote them (`heap_twin`). A buffer then takes up to 240 bytes
//! more of its pool.
//!
//! The places, the bytes expected there and what they become are the known
//! build's (`ochin-game`'s `CbvAlign`): this module only checks and writes.
//! Level 1 changes the pool's places one by one (each where its bytes are as
//! expected); level 2 also the per-view constant block, and the material
//! constant heap's unit (three shift counts in place and two round-ups that
//! go through code of ours, all or none).

use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect},
    Threading::GetCurrentProcess,
};

/// At `rva`, the bytes `expect` become `write` (as long).
#[derive(Clone, Copy, Debug)]
pub struct Swap<'a> {
    pub name: &'a str,
    pub rva: usize,
    pub expect: &'a [u8],
    pub write: &'a [u8],
}

/// At `rva`, the bytes `expect` (5 or more) become a jump to `body` in code
/// of ours, which jumps back after them.
#[derive(Clone, Copy, Debug)]
pub struct Detour<'a> {
    pub name: &'a str,
    pub rva: usize,
    pub expect: &'a [u8],
    pub body: &'a [u8],
}

/// What a level writes.
#[derive(Clone, Debug, Default)]
pub struct Plan<'a> {
    pub pool: Vec<Swap<'a>>,
    pub view_block: Option<Swap<'a>>,
    pub heap_shifts: Vec<Swap<'a>>,
    pub heap_rounds: Vec<Detour<'a>>,
}

/// What was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub pool: usize,
    pub view_block: bool,
    pub heap: bool,
}

/// Whether `len` bytes at `rva` lie in an image of `size` bytes.
fn fits(size: usize, rva: usize, len: usize) -> bool {
    rva.checked_add(len).is_some_and(|end| end <= size)
}

/// Whether the image (read through `read(rva, len)`) has `expect` at `rva`.
fn there(read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, rva: usize, expect: &[u8]) -> bool {
    read(rva, expect.len()).is_some_and(|b| b == expect)
}

/// Whether the material heap's places are all as expected (all or none),
/// and each detour's bytes are long enough for a jump.
fn heap_there(read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, plan: &Plan) -> bool {
    !plan.heap_shifts.is_empty()
        && plan.heap_shifts.iter().all(|s| s.expect.len() == s.write.len() && there(read, s.rva, s.expect))
        && plan.heap_rounds.iter().all(|d| d.expect.len() >= 5 && there(read, d.rva, d.expect))
}

/// The code of ours for a detour: `body`, then a jump from where it ends at
/// `stub` back to `back`.
fn stub_code(body: &[u8], stub: usize, back: usize) -> Option<Vec<u8>> {
    let mut code = body.to_vec();
    code.extend(crate::console_insn::jump(stub + body.len(), back)?);
    Some(code)
}

/// What replaces `len` bytes at `at`: a jump to `stub`, the rest no-ops.
fn entry_code(at: usize, stub: usize, len: usize) -> Option<Vec<u8>> {
    let mut code = crate::console_insn::jump(at, stub)?.to_vec();
    if code.len() > len {
        return None;
    }
    code.resize(len, 0x90);
    Some(code)
}

/// Writes `bytes` over the title's code at `at`.
///
/// # Safety
/// `at` lies in the title's mapped image and no title code runs yet.
unsafe fn put(at: usize, bytes: &[u8]) -> bool {
    let mut old = 0;
    // SAFETY: by the caller.
    unsafe {
        if VirtualProtect(at as *const _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
        let mut ignored = 0;
        VirtualProtect(at as *const _, bytes.len(), old, &mut ignored);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, bytes.len());
    }
    true
}

/// The material heap's places: our code first (nothing jumps there yet),
/// then the title's. False, with nothing of the title's written, if one is
/// not as expected or no code of ours can be placed within reach.
///
/// # Safety
/// As [`install`].
unsafe fn install_heap(base: usize, read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, plan: &Plan) -> bool {
    if !heap_there(read, plan) {
        return false;
    }
    let Some(first) = plan.heap_rounds.first() else {
        return false;
    };
    let Some(stubs) = crate::console_insn::near(base + first.rva) else {
        return false;
    };
    let mut entries = Vec::new();
    for (k, d) in plan.heap_rounds.iter().enumerate() {
        let at = base + d.rva;
        let stub = stubs + k * 64;
        let (Some(code), Some(entry)) = (stub_code(d.body, stub, at + d.expect.len()), entry_code(at, stub, d.expect.len())) else {
            return false;
        };
        if code.len() > 64 {
            return false;
        }
        // SAFETY: the fresh memory `near` made for code, which nothing runs yet.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, code.len()) };
        entries.push((at, entry));
    }
    // SAFETY: the checked places, before any title code runs.
    unsafe {
        FlushInstructionCache(GetCurrentProcess(), stubs as *const _, 64 * plan.heap_rounds.len());
        for s in &plan.heap_shifts {
            put(base + s.rva, s.write);
        }
        for (at, entry) in entries {
            put(at, &entry);
        }
    }
    true
}

/// Changes the title's code for `level` (0: nothing; 1: the pool; 2: also
/// the per-view block and the material heap), in the image mapped at `base`
/// with `size` bytes. Each place is checked against its expected bytes
/// first, and left as it is if they differ.
///
/// # Safety
/// The image stays mapped, it is the build `plan` was made for, and no
/// thread runs its code yet.
pub unsafe fn install(base: usize, size: usize, level: u32, plan: &Plan) -> Installed {
    let mut done = Installed::default();
    if level == 0 {
        return done;
    }
    // SAFETY: inside the mapped image (checked by `fits`), by the caller.
    let read = |rva: usize, len: usize| fits(size, rva, len).then(|| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) }.to_vec());
    if level >= 2 {
        // SAFETY: by the caller.
        done.heap = unsafe { install_heap(base, &read, plan) };
        if !done.heap {
            tracing::warn!("constant buffer alignment: the material constant heap's code differs or no room for ours, left as it is");
        }
        if let Some(v) = plan.view_block.filter(|v| v.expect.len() == v.write.len() && there(&read, v.rva, v.expect)) {
            // SAFETY: the checked place, before any title code runs.
            done.view_block = unsafe { put(base + v.rva, v.write) };
        }
    }
    for s in &plan.pool {
        if s.expect.len() != s.write.len() || !there(&read, s.rva, s.expect) {
            tracing::warn!(place = s.name, rva = format_args!("{:#x}", s.rva), "constant buffer alignment: bytes differ, left as they are");
            continue;
        }
        // SAFETY: the checked place, before any title code runs.
        if unsafe { put(base + s.rva, s.write) } {
            done.pool += 1;
        }
    }
    tracing::info!(level, pool = done.pool, view_block = done.view_block, heap = done.heap, "the title's constant buffers at 256 bytes (OCHIN_CBV_ALIGN)");
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic image: zeroes, with `put` bytes at their offsets.
    fn image(size: usize, put: &[(usize, &[u8])]) -> Vec<u8> {
        let mut image = vec![0u8; size];
        for &(at, bytes) in put {
            image[at..at + bytes.len()].copy_from_slice(bytes);
        }
        image
    }

    fn reader(image: &[u8]) -> impl Fn(usize, usize) -> Option<Vec<u8>> + '_ {
        |rva, len| fits(image.len(), rva, len).then(|| image[rva..rva + len].to_vec())
    }

    const MOV16: &[u8] = &[0x41, 0xb8, 0x10, 0, 0, 0];
    const MOV256: &[u8] = &[0x41, 0xb8, 0, 1, 0, 0];

    #[test]
    fn places_in_bounds_only() {
        assert!(fits(100, 94, 6));
        assert!(!fits(100, 95, 6));
        assert!(!fits(100, usize::MAX, 2));
        let im = image(100, &[(10, MOV16)]);
        let read = reader(&im);
        assert!(there(&read, 10, MOV16));
        assert!(!there(&read, 11, MOV16));
        assert!(!there(&read, 97, MOV16));
    }

    #[test]
    fn the_heap_is_all_or_none() {
        let shift = (0x40, &[0x48u8, 0xc1, 0xea, 0x04][..]);
        let round = (0x80, &[0x48u8, 0x83, 0xc2, 0x0f, 0x48, 0xc1, 0xea, 0x04][..]);
        let plan = Plan {
            heap_shifts: vec![Swap { name: "s", rva: shift.0, expect: shift.1, write: &[0x48, 0xc1, 0xea, 0x08] }],
            heap_rounds: vec![Detour { name: "r", rva: round.0, expect: round.1, body: &[0x48, 0x81, 0xc2, 0xff, 0, 0, 0, 0x48, 0xc1, 0xea, 0x08] }],
            ..Plan::default()
        };
        let both = image(0x100, &[shift, round]);
        assert!(heap_there(&reader(&both), &plan));
        let one = image(0x100, &[shift]);
        assert!(!heap_there(&reader(&one), &plan));
        // No shifts: nothing to do, not "all there".
        assert!(!heap_there(&reader(&both), &Plan::default()));
    }

    #[test]
    fn detour_code_jumps_there_and_back() {
        let at = 0x1_4000_1000usize;
        let stub = 0x1_4100_0000usize;
        let body = [0x48, 0x81, 0xc2, 0xff, 0, 0, 0, 0x48, 0xc1, 0xea, 0x08];
        let code = stub_code(&body, stub, at + 8).unwrap();
        assert_eq!(&code[..body.len()], &body);
        // A `jmp rel32` from the end of the body back to the 9th byte.
        assert_eq!(code[body.len()], 0xe9);
        let rel = i32::from_le_bytes(code[body.len() + 1..].try_into().unwrap());
        assert_eq!((stub + body.len() + 5) as i64 + i64::from(rel), (at + 8) as i64);
        let entry = entry_code(at, stub, 8).unwrap();
        assert_eq!(entry.len(), 8);
        assert_eq!(entry[0], 0xe9);
        assert_eq!(&entry[5..], &[0x90, 0x90, 0x90]);
        let rel = i32::from_le_bytes(entry[1..5].try_into().unwrap());
        assert_eq!((at + 5) as i64 + i64::from(rel), stub as i64);
        // Too short for a jump, or out of reach.
        assert!(entry_code(at, stub, 4).is_none());
        assert!(entry_code(at, at + (4usize << 30), 8).is_none());
    }

    #[test]
    fn the_pool_places_change_one_by_one() {
        // In code of a test's own, writable: two places as expected, one not.
        let mut im = image(0x100, &[(0x10, MOV16), (0x30, MOV16), (0x50, &[0x41, 0xb8, 0x20, 0, 0, 0])]);
        let plan = Plan {
            pool: [0x10, 0x30, 0x50].iter().map(|&rva| Swap { name: "p", rva, expect: MOV16, write: MOV256 }).collect(),
            ..Plan::default()
        };
        let base = im.as_mut_ptr() as usize;
        // SAFETY: our own buffer, which nothing runs.
        let done = unsafe { install(base, im.len(), 1, &plan) };
        assert_eq!(done, Installed { pool: 2, view_block: false, heap: false });
        assert_eq!(&im[0x10..0x16], MOV256);
        assert_eq!(&im[0x30..0x36], MOV256);
        assert_eq!(&im[0x50..0x56], &[0x41, 0xb8, 0x20, 0, 0, 0]);
        // Level 0: nothing.
        let mut im = image(0x100, &[(0x10, MOV16)]);
        let base = im.as_mut_ptr() as usize;
        // SAFETY: as above.
        assert_eq!(unsafe { install(base, im.len(), 0, &plan) }, Installed::default());
        assert_eq!(&im[0x10..0x16], MOV16);
    }
}
