//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures). What may and may not be stored here
//! is defined in docs/asset-policy.md.

pub mod prompts;
pub mod sgd5;

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    /// Changes to its code made before it is mapped.
    pub patches: &'static [CodePatch],
    /// The RPF9 archive the title opens first during its start, beside the executable.
    pub startup_archive: &'static str,
    /// The archives beside the executable, by name.
    pub archives: &'static [&'static str],
    /// Files of the package the title cannot start without, checked before
    /// it runs.
    pub required_files: &'static [RequiredFile],
    /// Checked offsets for the keyboard prompt hook.
    pub key_prompts: prompts::HookOffsets,
    /// The title's graphics heap, for `OCHIN_HEAP_TWIN` (`None`: not known
    /// for this build, the switch does nothing).
    pub graphics_heap: Option<GraphicsHeap>,
    /// The changes `OCHIN_CBV_ALIGN` makes (`None`: not known for this
    /// build, the switch does nothing).
    pub cbv_align: Option<CbvAlign>,
    /// Offsets in the mapped image of flag stores that `OCHIN_WRITE_SITES=auto`
    /// makes look first (`ochin_loader::write_sites`).
    pub write_sites: &'static [u32],
}

/// How the title asks for its graphics heap: one reservation below 4 GiB of
/// `total` bytes with allocation type `kind`, later split into parts whose
/// first `prefix` bytes (the heap's first two parts) stay as they are and
/// whose rest gets the twin in the card's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsHeap {
    pub total: usize,
    pub prefix: usize,
    pub kind: u32,
}

/// A change to title code that goes through code of ours: at `rva`, the
/// bytes `expect` become a jump to `body` (our own instructions), which
/// jumps back to the instruction after them.
#[derive(Debug, Clone, Copy)]
pub struct CodeDetour {
    pub name: &'static str,
    pub rva: u32,
    pub expect: &'static [u8],
    pub body: &'static [u8],
}

/// The places `OCHIN_CBV_ALIGN` changes so that the title's constant
/// buffers start on 256 bytes, the PC's constant buffer placement, instead
/// of 16. Each is checked against `expect` before anything is written.
#[derive(Debug, Clone, Copy)]
pub struct CbvAlign {
    /// Level 1: the alignment its transient pool is asked for, 16 -> 256,
    /// at each place a constant buffer is put in that pool (the same
    /// instruction with another immediate). Each place on its own.
    pub pool: &'static [CodePatch],
    /// Level 2: the per-view constant block's alignment, 1 -> 256.
    pub view_block: CodePatch,
    /// Level 2: the material constant heap counted in 256-byte units instead
    /// of 16: three shift counts 4 -> 8 in place, and two round-ups that need
    /// a longer immediate than fits, through code of ours. All or none.
    pub heap_shifts: &'static [CodePatch],
    pub heap_rounds: &'static [CodeDetour],
}

/// `mov r8d, 10h` and `mov r8d, 100h`.
const MOV_R8D_16: &[u8] = &[0x41, 0xb8, 0x10, 0x00, 0x00, 0x00];
const MOV_R8D_256: &[u8] = &[0x41, 0xb8, 0x00, 0x01, 0x00, 0x00];

/// A pool alignment place of [`CbvAlign::pool`].
const fn pool_site(name: &'static str, rva: u32) -> CodePatch {
    CodePatch { name, rva, expect: MOV_R8D_16, write: MOV_R8D_256 }
}

/// A file of the package that the build needs, relative to its folder
/// (`/`-separated), with its size in a copy that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiredFile {
    pub path: &'static str,
    pub size: u64,
    /// What the title does without it, as told to the player.
    pub without: &'static str,
}

/// A change to title code: at `rva`, the bytes `expect` (a short signature
/// checked before anything is written) become `write`, our own code.
#[derive(Debug, Clone, Copy)]
pub struct CodePatch {
    /// Our name for it, as logged.
    pub name: &'static str,
    pub rva: u32,
    pub expect: &'static [u8],
    pub write: &'static [u8],
}

/// `mov eax, 6; ret`: the upscaler a Series X uses.
const UPSCALER_6: &[u8] = &[0xb8, 0x06, 0x00, 0x00, 0x00, 0xc3];

/// Builds we support.
pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    label: "Xbox Series master",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    // The title picks its upscaler by console: on a Series S with the
    // FidelityFX upscaler's capability, FSR 4 (type 7), else its own
    // (type 6, as on a Series X). Both functions that make the choice
    // return 6, so a Series S runs its own render profile with its own
    // upscaler. (From fxceless/victory-fork#798, where FSR 4's frames were
    // black with `--console series-s`.) On this tree FSR 4 runs, through
    // the translator, and costs: in the prologue's cell (RTX 3090 Ti,
    // 4,300 to 4,700 draws a frame) a median of 28.5 frames a second with
    // it against 30.9 without, 88 against 38 MB a frame of title memory
    // copied for the card and 21.6 against 0.8 MB a frame copied back.
    // Not applied when the title's FidelityFX path is asked for (DLSS,
    // frame generation, `OCHIN_FSR_PATH`: `darner run` says so).
    patches: &[
        CodePatch {
            name: "upscaler choice",
            rva: 0x7e_93f0,
            expect: &[0x48, 0x83, 0xec, 0x28, 0x80, 0x3d],
            write: UPSCALER_6,
        },
        CodePatch {
            name: "upscaler choice (the per-frame copy)",
            rva: 0x540_0190,
            expect: &[0x48, 0x83, 0xec, 0x28, 0x48, 0x8b],
            write: UPSCALER_6,
        },
    ],
    startup_archive: "appdata0.rpf",
    archives: &[
        "anim.rpf",
        "appdata0.rpf",
        "audio.rpf",
        "common.rpf",
        "data.rpf",
        "levels.rpf",
        "movies.rpf",
        "navmeshes.rpf",
        "packs.rpf",
        "script.rpf",
        "shaders.rpf",
        "textures.rpf",
    ],
    // A key the title looks up while loading is registered only from this
    // texture database. A package without it (a `data/ttdb` of another
    // packaging: `ttdb_peds.ttpf`, `ttdb_props.ttpf`, `textures_loose.ttpf`
    // and no `graphics` folder) never opens it, and the title stops at its
    // own breakpoint, +0x3e42541, with nothing saying why (#421, #595,
    // #1622).
    required_files: &[RequiredFile {
        path: "data/ttdb/graphics/ttdb_graphics.ttpf",
        size: 34_411_776,
        without: "the title stops while loading, at its own breakpoint +0x3e42541 (#421)",
    }],
    key_prompts: prompts::HookOffsets {
        movie_address_builder: prompts::PointerOffset(0x62f_3388),
        string_assign: prompts::CodeOffset(0xeb_ba60),
    },
    // 185 MB in five parts; the first two (10 MB and 1 MB) keep their
    // treatment, the last three are the transient pool, the per-frame arenas
    // and the constant heaps the card reads.
    graphics_heap: Some(GraphicsHeap { total: 0xb90_0000, prefix: 0xb0_0000, kind: 0x4_2000 }),
    cbv_align: Some(CbvAlign {
        pool: &[
            pool_site("graphics constants, copied", 0x3_78dd),
            pool_site("graphics constants, written by a callback", 0x248_d6ed),
            pool_site("graphics constants, copied (second form)", 0x4d9_f530),
            pool_site("compute constants, copied", 0x4_c11d),
            pool_site("compute constants, written by a callback", 0x248_d79d),
            pool_site("compute constants, copied (second form)", 0x4ee_ccd0),
        ],
        view_block: CodePatch {
            name: "per-view constant block",
            rva: 0x2bd_271a,
            expect: &[0x41, 0xb8, 0x01, 0x00, 0x00, 0x00],
            write: MOV_R8D_256,
        },
        heap_shifts: &[
            // shr rdx, 4 -> 8: the heap's units from its bytes.
            CodePatch {
                name: "material heap: units",
                rva: 0x5ac_f120,
                expect: &[0x48, 0xc1, 0xea, 0x04],
                write: &[0x48, 0xc1, 0xea, 0x08],
            },
            // shl rax, 4 -> 8: a unit's address.
            CodePatch {
                name: "material heap: address of a unit",
                rva: 0xf_a08f,
                expect: &[0x48, 0xc1, 0xe0, 0x04],
                write: &[0x48, 0xc1, 0xe0, 0x08],
            },
            // shr rax, 4 -> 8: the first unit given back.
            CodePatch {
                name: "material heap: first unit given back",
                rva: 0x4fb_0356,
                expect: &[0x48, 0xc1, 0xe8, 0x04],
                write: &[0x48, 0xc1, 0xe8, 0x08],
            },
        ],
        heap_rounds: &[
            // add rdx, 0Fh; shr rdx, 4 -> add rdx, 0FFh; shr rdx, 8.
            CodeDetour {
                name: "material heap: units taken",
                rva: 0xf_9f11,
                expect: &[0x48, 0x83, 0xc2, 0x0f, 0x48, 0xc1, 0xea, 0x04],
                body: &[0x48, 0x81, 0xc2, 0xff, 0x00, 0x00, 0x00, 0x48, 0xc1, 0xea, 0x08],
            },
            // add r8, 0Fh; shr r8, 4 -> add r8, 0FFh; shr r8, 8.
            CodeDetour {
                name: "material heap: units given back",
                rva: 0x4fb_033b,
                expect: &[0x49, 0x83, 0xc0, 0x0f, 0x49, 0xc1, 0xe8, 0x04],
                body: &[0x49, 0x81, 0xc0, 0xff, 0x00, 0x00, 0x00, 0x49, 0xc1, 0xe8, 0x08],
            },
        ],
    }),
    // `or byte [r9+9eh], 1` and `or byte [r9+31h], 80h`: "drawn this frame"
    // flags raised again at nearly every use, in memory the card reads.
    write_sites: &[0x4e9_d2ae, 0x4e9_d821],
}];

/// What is wrong with a package's required files: those not there, and
/// those of another size than in a copy that runs (`(path, size)`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PackageCheck {
    pub missing: Vec<&'static RequiredFile>,
    pub other_size: Vec<(&'static RequiredFile, u64)>,
}

/// Checks the build's required files in the package folder `dir`.
pub fn check_package(build: &'static KnownBuild, dir: &std::path::Path) -> PackageCheck {
    let mut check = PackageCheck::default();
    for file in build.required_files {
        let path = file
            .path
            .split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part));
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() == file.size => {}
            Ok(m) if m.is_file() => check.other_size.push((file, m.len())),
            _ => check.missing.push(file),
        }
    }
    check
}

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_builds_are_well_formed() {
        for build in KNOWN_BUILDS {
            assert_eq!(build.blake3.len(), 64);
            assert!(build.blake3.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(
                identify(&build.blake3.to_uppercase()).map(|b| b.label),
                Some(build.label)
            );
            for patch in build.patches {
                assert!(!patch.write.is_empty(), "{}", patch.name);
                assert_eq!(patch.expect.len(), patch.write.len(), "{}", patch.name);
            }
            if let Some(cbv) = build.cbv_align {
                // Same-length swaps; detours long enough for a 5-byte jump.
                for p in cbv.pool.iter().chain(cbv.heap_shifts).chain([&cbv.view_block]) {
                    assert_eq!(p.expect.len(), p.write.len(), "{}", p.name);
                    assert_ne!(p.expect, p.write, "{}", p.name);
                }
                for d in cbv.heap_rounds {
                    assert!(d.expect.len() >= 5 && !d.body.is_empty(), "{}", d.name);
                }
            }
            if let Some(heap) = build.graphics_heap {
                // Whole 64 KiB pages below 4 GiB, the twin's part not empty.
                assert!(heap.prefix < heap.total && heap.total <= u32::MAX as usize, "{heap:?}");
                assert!(heap.total.is_multiple_of(64 << 10) && heap.prefix.is_multiple_of(64 << 10), "{heap:?}");
            }
        }
        assert!(identify("00").is_none());
    }

    #[test]
    fn required_files_are_relative_and_sized() {
        for build in KNOWN_BUILDS {
            for file in build.required_files {
                assert!(
                    !file.path.starts_with('/')
                        && !file.path.contains('\\')
                        && !file.path.contains(".."),
                    "{}",
                    file.path
                );
                assert!(file.size > 0 && !file.without.is_empty(), "{}", file.path);
            }
        }
    }

    /// A package folder of our own making, with the build's required files
    /// at the given sizes (`None`: left out).
    fn package(name: &str, sizes: &[Option<u64>]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ochin-game-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, size) in KNOWN_BUILDS[0].required_files.iter().zip(sizes) {
            if let Some(size) = size {
                let path = file
                    .path
                    .split('/')
                    .fold(dir.clone(), |p, part| p.join(part));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::File::create(&path)
                    .unwrap()
                    .set_len(*size)
                    .unwrap();
            }
        }
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_complete_package_passes() {
        let build = &KNOWN_BUILDS[0];
        let sizes: Vec<_> = build.required_files.iter().map(|f| Some(f.size)).collect();
        let dir = package("complete", &sizes);
        assert_eq!(check_package(build, &dir), PackageCheck::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_resized_file_is_named() {
        let build = &KNOWN_BUILDS[0];
        let none: Vec<_> = build.required_files.iter().map(|_| None).collect();
        let dir = package("missing", &none);
        let check = check_package(build, &dir);
        assert_eq!(check.missing.len(), build.required_files.len());
        assert!(check.other_size.is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        let short: Vec<_> = build
            .required_files
            .iter()
            .map(|f| Some(f.size / 2))
            .collect();
        let dir = package("short", &short);
        let check = check_package(build, &dir);
        assert!(check.missing.is_empty());
        assert_eq!(
            check
                .other_size
                .iter()
                .map(|(f, n)| (f.path, *n))
                .collect::<Vec<_>>(),
            build
                .required_files
                .iter()
                .map(|f| (f.path, f.size / 2))
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
