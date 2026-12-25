# Workflow

How the work is run, debugged and checked. It's the process that took the first title from an
empty workspace to playable.

## Roles
- **Coordinator** (the main session, on `main`): owns the ABI, `docs/`, `config/game.toml`, the
  root `Cargo.toml`, and all merges. It splits the work, writes the briefs, merges and verifies, and
  integrates whatever falls between streams.
- **Streams**: subagents, at most the number `docs/project.md` allows running at once. Each works
  in its own git worktree on its own branch, and only touches the files it owns.

### Default ownership (adjust in docs/project.md)
| stream | owns |
|---|---|
| recompiler | `crates/ppc`, `crates/analyse`, `crates/recomp`, `crates/abi/src/{int,cr,fpu,vmx,sj}.rs` (helpers only), `config/switch_tables.toml` |
| runtime / kernel | `crates/runtime/src/{kernel,platform}/`, `memory.rs`, `heap.rs`, `loader.rs`, `imports.rs`, `vfs.rs`, `xam.rs`, `debug.rs`, `log.rs`, `config/hooks.toml` |
| GPU | `crates/xenos`, `crates/runtime/src/gpu/` (except `window.rs` input handling) |
| audio / input / saves | `crates/xma`, `crates/runtime/src/{apu,input.rs}`, the content/profile parts of `xam.rs` (agree on this split with the runtime stream), `scripts/autopress/` |
| overlay | `crates/runtime/src/overlay/`, `crates/xex/src/xdbf.rs`, marked `// overlay hook` lines elsewhere |
| game fixes | `crates/runtime/src/game/` (title-specific workarounds) |

Shared files (`crates/runtime/src/main.rs`, `lib.rs`, `Cargo.toml`s): keep edits small and say in
the report what you changed, so the coordinator can resolve conflicts.

## Worktrees
```sh
MAIN=$PWD; S=gpu                                  # stream name
git worktree add ../wt-$S -b $S                   # or .claude/worktrees/$S
cd ../wt-$S
ln -s "$MAIN/game" game                           # game files: never copied, never committed
for d in "$MAIN"/generated/guest-*; do            # share the recompiler output with main
  n=$(basename "$d"); [ "$n" = guest-stub ] || ln -s "$d" "generated/$n"
done
ln -s "$MAIN/generated/symbols.tsv" generated/ 2>/dev/null
```
- The first build in a new worktree compiles everything into its own `target/` (the whole guest:
  record the time in the notes). Don't share `target/` between worktrees that build at the same time.
- **Before regenerating in a worktree** (recompiler changes, new hooks), delete the symlinks
  (`find generated -maxdepth 1 -type l -delete`), then run `xrecomp`. Otherwise it writes through
  them into main's `generated/`, and every other worktree builds against code that doesn't match
  its sources.
- Commits in a stream use the identity from `docs/project.md`. Never push.

## Briefing a stream
A brief is the only context the subagent gets. Include:
- the goal and the "done" check (a frame number that must show X, a test, an fps figure);
- the files it owns, and the ones it must not touch;
- what's already ruled out, and the plan doc to read;
- that it must record its findings with numbers in `docs/notes.md` and commit on its branch;
- the build cap (`-j`) and the run commands below.

## Merging and verifying (coordinator)
After each stream:
1. `git merge --no-ff <stream>` on main; resolve conflicts in shared files.
2. Regenerate if the recompiler or hooks changed, then build:
   `nix-shell --run 'cargo build --release -j 8 --bin <binary>'`.
3. Run the tests (`nix-shell --run 'cargo test -j 8'` runs the default members, `crates/*`). With
   `RECOMP_XEX=game/default.xex`, the tests that need the real XEX run too. Run twice: flaky tests
   are usually real memory bugs (see pitfalls).
4. Do a headless run with frame dumps over the content the stream changed, look at the frames, and
   compare fps and counters with the previous check.
5. Write `## Check on main after <stream> (date)` in the notes: tests passed, run length, fps,
   the frames you checked and what they show.
6. Clean up: `git worktree remove ../wt-<stream>` and `git branch -d <stream>`.

## Runs
```sh
nix-shell --run 'cargo run --release -j 8 --bin xrecomp -- config/game.toml'   # → generated/
nix-shell --run 'cargo build --release -j 8 --bin <binary>'   # config/game.toml runtime_binary
nix-shell --run 'target/release/<binary> game --headless --seconds 60 --log-dir build/run1 --user build/user1'
```
`<binary> GAME [--headless] [--seconds N] [--log-dir DIR] [--user DIR] [--trace-imports]
[--break-import NAME]... [--dump-imports] [--symbols generated/symbols.tsv] [--quiet]
[--autopress] [--record FILE] [--replay FILE]`

- `--log-dir`: the main log (`<binary>.log`, after the binary) and `files.log` (every file the game opens). Use one
  directory per run under `build/`.
- `--user`: saves, profile, settings and achievements. Use **a fresh directory per run** so runs
  don't affect each other, or copy a prepared one (e.g. a save made by an earlier run).
- `--seconds N`: stops after N s and dumps every guest thread's back chain (handy for hangs).
- `--trace-imports`, `RECOMP_TRACE_FRAMES=from[:to]`: log every import call, either for the whole
  run or for a frame range. `--break-import NAME` stops at that import with a backtrace.
- With `--symbols`, backtraces print `sub_` names.

### Measuring
- Check that nothing else uses the GPU or CPU first (`nvidia-smi`, `top`): a game in the background
  makes every number wrong.
- Compare **interleaved** runs (A, B, A, B, A, B), at least three each, not one of each.
- Measure **frame by frame** (per-frame times, percentiles, the share of frames at the target), not
  span averages: loading and the slow frames at a scene's end hide in averages.
- Per-thread CPU: `/proc/<pid>/task/*/stat`, or `perf record -t <tid>`. `taskset -c 0-2` makes a
  run CPU-bound when the GPU is too fast to show a CPU change.
- Picture checks: byte-compare only frames that are deterministic run to run (menus, with the
  frame clock if you have one). Races and attract modes vary with timing; check those by eye and by
  histogram, and against two reference runs.
- Don't build while a timing or picture run is going.
- To bisect a miscompile: `xrecomp --register-locals off`, then `--locals-range LO-HI` (hex guest
  addresses), then `-C llvm-args=-opt-bisect-limit=N` on the guest crate.

### Scripted input (autopress)
`--autopress` with `RECOMP_AUTOPRESS_SEQ=@scripts/autopress/<name>.txt` (or an inline list) presses
one step every 90 presented frames, starting at frame 150. The last step repeats. A step is held for
8 frames, or for the whole period with `!`. Without a sequence, `--autopress` alternates START and A.

Syntax: steps are separated by spaces, commas or newlines, and `#` starts a comment. A step is buttons
joined by `+`: `S`/`START`, `BACK`, `A`, `B`, `X`, `Y`, `U`, `D`, `L`, `R`, `LB`, `RB`, `LT`, `RT`
(triggers fully pressed), and `-` for nothing. Suffixes: `!` holds for the whole period, and `*N`
repeats the step N times. `RECOMP_AUTOPRESS_PERIOD` changes the period, and `RECOMP_AUTOPRESS_UNTIL`
stops at a frame.

```
# scripts/autopress/main_menu.txt: title, profile, main menu
S A S A        # PRESS START, close the profile dialog
D*3 A          # fourth menu entry
-              # then nothing
```
Frame counts depend on load times, so check each script with frame dumps, and in the script's
README note which frame shows what. `--record FILE` writes the port-0 pad state per change, and
`--replay FILE` plays it back.

### Frame dumps
`RECOMP_DUMP_FRAMES=dir[:every[:from-to]]` writes presented frames as `frame_NNNNN.ppm`. Convert
them to PNG to look at them (the Read tool shows PNG):
```sh
nix-shell -p imagemagick --run 'magick build/run1/frames/frame_01800.ppm build/run1/f1800.png'
nix-shell -p imagemagick --run 'magick in.ppm -crop 640x360+320+180 crop.png'   # full-res detail
```
Compare a frame number across runs, or measure: the mean brightness of row bands, or a patch's mean,
gives you before/after numbers for the notes. `RECOMP_DUMP_WINDOW=dir[:N]` copies the presented
swapchain image (windowed runs, overlay included).

### GPU debugging
- `RECOMP_DUMP_RESOLVES=dir[:frame[-last]]` (default frame 1800): logs that frame's draws (targets,
  exp bias, MSAA, blend, textures with format/signs/swizzle, PS constants, rectangle vertices) and
  resolves, and writes each resolve source as `.pfm` (floats) and `.ppm`. This is the main tool for
  wrong images: follow the post-processing chain resolve by resolve.
- `RECOMP_DUMP_SHADERS=dir`: microcode and translated WGSL per shader hash.
- `RECOMP_LOG_DRAWS=N`: register state of the first N draws.
- `RECOMP_TRACE_PREDICATION=frame`: predicated PM4 packets (predicated tiling).
- `RECOMP_VK_VALIDATION=1`: the Khronos validation layer (the shell sets `VK_LAYER_PATH`). Keep
  it silent.
- Bisecting switches: `RECOMP_MSAA=0`, `RECOMP_NO_EDRAM_TRANSFER=1`, `RECOMP_NO_EDRAM_SYNC=1`,
  `RECOMP_CPU_RESOLVE=1`, `RECOMP_NO_HOST_IMPORT=1`, `RECOMP_NO_RENDERER=1`,
  `RECOMP_TEST_SHADERS=1` (with `RECOMP_TEST_COLOR=r,g,b,a`). If a bug survives every switch, the
  cause is elsewhere. Skipping or forcing state on one draw (by shader hash) narrows it down fast.

### Game-state debugging
- `RECOMP_WATCH=addr,...`: logs calls through the function table to those guest functions
  (r3–r8, lr, result; once per change). `RECOMP_WATCH_PEEK=r4*350*10,...`: words to show with
  each call, following pointers from an argument register. Direct `bl` calls aren't seen.
- `RECOMP_PEEK=addr[*off...][#n],...`: polls globals every 5 ms and logs changes with the frame.
- `RECOMP_SAMPLE=tid:from_frame[:samples]`: back-chain histogram per guest thread (0 = all).
  It shows the per-frame call tree without hooks.
- `RECOMP_LOG_READS=1`: every file read. `RECOMP_DISC_MBPS=12`: disc-speed reads (timing races).

### Memory corruption: gdb hardware watchpoints
When a guest or host value changes and you don't know who wrote it (or a test is flaky):
```sh
nix-shell --run 'nix-shell -p gdb --run "gdb --args target/release/<binary> game --headless --seconds 60"'
(gdb) handle SIGSEGV nostop noprint pass     # the runtime uses faults on purpose (write tracking)
(gdb) break <a function that runs after the address is allocated>
(gdb) run
(gdb) watch -l *(unsigned int *)0x1XXXXXXXX  # host = GUEST_BASE (0x1_0000_0000) + guest addr
(gdb) continue                               # stops at the writing instruction; bt
```
- x86-64 has 4 hardware watchpoints of up to 8 bytes each.
- Run with `RECOMP_XMA_POLL=1` under gdb. XMA register trapping uses SIGSEGV + single-step (SIGTRAP),
  which interferes with the debugger.
- For a test: `cargo test --no-run` prints the test binary path; run it under gdb with the test name
  and `--test-threads=1`.

## Environment reference
| variable | effect |
|---|---|
| `RECOMP_XEX` | tests: path to a real `default.xex` (tests skip without it) |
| `RECOMP_DUMP_FRAMES`, `RECOMP_DUMP_WINDOW` | frame dumps (above) |
| `RECOMP_DUMP_RESOLVES`, `RECOMP_DUMP_SHADERS`, `RECOMP_LOG_DRAWS`, `RECOMP_TRACE_PREDICATION` | GPU traces |
| `RECOMP_CP_SLOW=ms`, `RECOMP_CP_TIMELINE=first[-last]`, `RECOMP_RENDER_TIMERS=1` | CP and renderer timing: packets slower than ms, every ring segment of those frames, the draw-time split on the frame line (the clock reads cost ~0.5 ms a frame) |
| `RECOMP_VK_VALIDATION` | validation layer |
| `RECOMP_INDEX_CACHE=0`, `RECOMP_STATE_SKIP=0`, `RECOMP_TEX_MEMO=0`, `RECOMP_CONST_RANGES=0`, `RECOMP_PARTIAL_SET1=0`, `RECOMP_SET1_KEEP=0`, `RECOMP_CONST_POISON=1` | per-draw CP shortcuts off, for bisecting; poison: NaN in the float constants a draw doesn't upload (`docs/plans/gpu-renderer.md`) |
| `RECOMP_TEXTURE_WATCH=0` | no write tracking: textures hashed every frame (`gpu/watch.rs`) |
| `RECOMP_PHYSICAL_DMABUF=0/1` | guest physical memory from the GPU driver: default on RADV only; `0` off, `1` on any driver (`vk/physical.rs`) |
| `RECOMP_MSAA=0`, `RECOMP_NO_EDRAM_SYNC`, `RECOMP_NO_EDRAM_TRANSFER`, `RECOMP_CPU_RESOLVE`, `RECOMP_NO_HOST_IMPORT`, `RECOMP_NO_RENDERER`, `RECOMP_TEST_SHADERS`, `RECOMP_TEST_COLOR` | renderer fallbacks / bisecting |
| `RECOMP_AUTOPRESS_SEQ`, `RECOMP_AUTOPRESS_PERIOD`, `RECOMP_AUTOPRESS_UNTIL` | scripted input |
| `RECOMP_LOG_PAD` | pad mapping, button changes, Back+Start progress |
| `RECOMP_NO_AUDIO`, `RECOMP_DUMP_AUDIO=file.wav`, `RECOMP_AUDIO_LATENCY=ms`, `RECOMP_VOLUME`, `RECOMP_VOLUME_MUSIC`, `RECOMP_VOLUME_EFFECTS` | audio |
| `RECOMP_XMA_POLL` | poll the XMA registers instead of trapping |
| `RECOMP_OVERLAY=stats[:compact\|full],panel[=settings\|achievements],toast`, `RECOMP_OVERLAY_SIZE=WxH`, `RECOMP_UNLOCK_ACHIEVEMENT=id,...@frame`, `RECOMP_WINDOW_SIZE=WxH` | overlay checks |
| `RECOMP_TRACE_FRAMES`, `RECOMP_WATCH`, `RECOMP_WATCH_PEEK`, `RECOMP_PEEK`, `RECOMP_SAMPLE`, `RECOMP_LOG_READS`, `RECOMP_DISC_MBPS` | game-state debugging |
| `RECOMP_NO_GAME_FIXES` | turn off the title-specific fixes in `crates/runtime/src/game/` |
| `RECOMP_DEBUG_BCTR=addr` | analysis: trace jump-table detection for one `bctr` |

Also: `RECOMP_CONFIG=path` (or `<binary> --config FILE`) picks the game config; `RECOMP_VIDEO_MODE=WxH`
overrides `[video]`; `RECOMP_ALLOW_STUB=1` lets the runtime start on the guest stub (normally it refuses until
`xrecomp` has run); `RECOMP_SAMPLE_SKIP=addr,...` skips wait wrappers in `RECOMP_SAMPLE` profiles;
`XENOS_CORPUS=dir` runs the shader corpus test on a folder of the game's shaders.
