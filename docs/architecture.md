# Architecture

```
 user's files (outside repo)             VIctory
 ───────────────────────────             ─────────────────────────────────────────
 game assets ──────────────────────────► ochin-pipeline + ochin-game
                                         (ochin-formats, ochin-shader)
                                                    │
                                                    ▼
                                         cache_dir: converted data
                                                    │
 game executable ─► ochin-loader ────► title code (native x86-64)
                    prepare, map, bind      │ imports
                                            ▼
                                         ochin-hle ── host Windows (shared APIs)
                                            │ D3D12.X
                                            ▼
                                         ochin-gpu ─► host D3D12
                                            │ shaders at pipeline creation
                                            ▼
                                         ochin-shader ◄─► cache_dir
```

Shaders are translated when the title creates a pipeline, from the bytes it
passes, wherever it loaded them from (executable, archive, memory).
Converting them ahead of time from files is only a warm-up.

## Crates

| Crate | Role |
|-------|------|
| `ochin-core` | config, asset-policy guard, logging |
| `ochin-pe` | read-only PE32+ and import-library analysis |
| `ochin-loader` | prepare, map, bind, inline call/entry hooks (`callhook`), and start the title image |
| `ochin-hle` | console API implementations, host pass-through policy, and native mouse/map/menu input hooks (`mousehook`, `gameinput`) |
| `ochin-gpu` | D3D12.X objects, command lists and GPU memory → host D3D12 |
| `ochin-shader` | Xbox shader containers → host shaders |
| `ochin-formats` | the GPU's texture layouts (sizes, tiling, detiling), BCPack, audio codecs |
| `ochin-pipeline` | converter trait, content-addressed cache |
| `ochin-game` | the title-specific formats, build identities, hooks |
| `apps/ochin-nvidia` | command-line front end |
| `xtask` | asset-policy check, git hooks |
| `tests/fixtures/hle-probe` | a stand-in "title" (our own code) for loader tests |

Everything except `ochin-game` is platform-level and can be tested with
any Xbox Series title.

## Import resolution

For every `dll!function` the title imports, in order:

1. our implementation in `ochin-hle::modules` (always wins);
2. the host's own function, if `HostPolicy` allows that DLL;
3. an export of a DLL the title ships beside its executable, mapped like
   the executable (only DLLs neither of the above serves);
4. a generated stub that names the import when called (`--unimplemented
   trap` breaks into the debugger and aborts; `zero` logs once and returns 0).

`LoadLibrary*` of a console-only DLL we implement (e.g. `xgameruntime.dll`)
returns a pseudo handle; `GetProcAddress` on it finds our functions.
`LoadLibrary*` of a title DLL returns its mapped image, mapping it first if
nothing imports it. By name, as by import, a title gets only host DLLs
`HostPolicy` passes through, and `GetProcAddress` on one returns our
override where import binding would.
`QueryApiImpl` hands out our runtime objects by provider and interface id
(`ochin-hle::modules::xgameruntime` lists the areas); online areas answer
as an offline console. Game saves are files under `OCHIN_DATA_DIR`.

Title storage is a drive on the console, and titles build paths on that.
`ochin-hle::modules::files` binds every path-taking title import
(kernel32 and the C/C++ runtime) and rewrites paths on a virtual drive to
the host folder behind it; persistent local storage is one such drive over
a folder under `OCHIN_DATA_DIR`. Other paths reach the host unchanged.

An exe's code reaches its static TLS as slot 0; mapped as a DLL it gets
another slot, so the loader redirects those loads (`ochin-loader::tls`).
`ochin-loader::callhook` uses the same `rel32`-reachable trampoline pool for
verified call-site redirects and entry/return hooks (`ochin-hle::mousehook`
for 1:1 mouse camera injection, vehicle auto-center bypass, 1:1 map drag and
cursor-pivot zoom, and native `fwui` menu hover focus, coordinated with
`ochin-hle::modules::gameinput` and `lifecycle`).
`victory run --execute` installs a crash reporter that names faults as
`module+rva` and unwinds the faulting thread's stack
(`ochin-loader::crash`).

`victory census` shows this classification without running anything (it
does not map title DLLs; `victory run` without `--execute` does).

## Shaders

`ochin_shader::ir::build` turns a native program into SSA, one
instruction per machine instruction. `ochin_shader::structure` then
removes EXEC: lane masks become per-lane booleans, wave-wide mask tests
become per-lane branches, and vector instructions keep a guard only where
a lane can reach them with its EXEC bit clear. `ochin_shader::resource`
traces each descriptor and scalar memory address to the root parameter it
comes from (table, heap, root descriptor or constant). A descriptor a
waterfall loop reads from the first lane (`v_readfirstlane_b32`) is traced
to the per-lane load or choice that gives each lane its own (a mask's
`v_cndmask_b32`, or an if/else whose arms each set it: traced on the paths
the lanes take, from structurisation), and accessed with a non-uniform heap
index in one pass. `victory translate`
runs every shader it finds (containers, SGD5 files) through these and
lists what they cannot handle yet.
