# Pitfalls

Lessons from the first title, written to apply to any game. Each entry gives the symptom, the
cause and where to look. "Seen in one title" means it happened once. Check whether your game does the
same before assuming it does. Add new generic lessons here; title-specific details go in `notes.md`.

## Recompiler and ABI

### setjmp/longjmp are done by unwinding
- **Symptom:** a crash or abort at the first `longjmp`, or code after a `setjmp` running twice with
  stale registers.
- **Cause:** Rust has no setjmp. `longjmp` becomes `abi::guest_longjmp`, which unwinds with a
  `LongJmp` payload. Each function with a setjmp site runs its body in `catch_unwind` and restores
  the context it saved. This needs `panic = "unwind"` in every profile and `extern "C-unwind"` on
  every guest function. `panic = "abort"` or a plain `extern "C"` breaks it.
- **Where:** `[setjmp]` in `config/game.toml` (found by pattern: `mfcr r4; stfd f14,0(r3)`),
  `crates/abi/src/sj.rs`, the recompiler's setjmp sites in the report, `docs/plans/abi.md`.

### Data inside code pages
- **Symptom:** the analysis creates a bogus function, or gap discovery decodes garbage.
- **Cause:** a literal (seen in one title: a pointer right after a `blr`) inside `.text`.
- **Where:** `invalid_instructions` in `config/game.toml`. Check that "non-zero words outside
  functions" is 0 in the report.

### Save/restore helpers must match
- **Symptom:** recomp-init or xrecomp stops with a helper mismatch, or registers are corrupted
  after calls.
- **Cause:** `__savegprlr_N`/`__restgprlr_N`/fpr/vmx helpers are found by pattern and inlined at
  every call. A missing or misidentified helper breaks every caller.
- **Where:** `[helpers]` in `config/game.toml`, the analysis output.

### DAZ/FTZ on every guest thread
- **Symptom:** tiny float differences, slow paths in denormal-heavy code (physics, audio), or
  results that differ between threads.
- **Cause:** the 360's FPU flushes denormals (as the guest code expects). The runtime sets
  MXCSR DAZ|FTZ per guest thread. Every host thread that runs guest code needs it too: interrupt
  threads (vblank, CP), the audio callback thread and any new helper threads. VMX: VSCR NJ isn't
  modelled.
- **Where:** `kernel/thread.rs` (thread start, `spawn_host_guest`), `docs/plans/abi.md`.

### RUSTFLAGS replaces the config's flags
- **Symptom:** a build that's slower, links with another linker, or (once register locals or other
  codegen flags are in `.cargo/config.toml`) miscompiles the game.
- **Cause:** `RUSTFLAGS` in the environment replaces every `rustflags` in `.cargo/config.toml`; it
  doesn't add to them. Likewise a `[target.<triple>]` rustflags list replaces `[build]` rustflags for
  that target, so the `[build]` list does nothing on Linux.
- **Where:** never set `RUSTFLAGS`; put flags in the target section of `.cargo/config.toml`.

### LLVM early tail duplication miscompiles localized functions
- **Symptom:** with `register_locals` on, one guest function computes a wrong value (the first
  title: a value lost on one path of a localized function's `loop { match }` dispatch, wrong at
  opt-level 2 only), and the game misbehaves far from it.
- **Cause:** an LLVM bug in early tail duplication, exposed by locals in the dispatch loop.
- **Where:** `.cargo/config.toml` passes `-C llvm-args=-disable-early-taildup` (no measurable cost).
  Keep it. If a localized build misbehaves again: `xrecomp --register-locals off` to confirm, then
  `--locals-range LO-HI` to bisect the function, then `-opt-bisect-limit` on its crate. Tested on the
  first title and not worth it: guest opt-level 3 and thin LTO (both ~10% slower), static relocation.

### 16-byte reversal stays byte moves
- **Symptom:** guest code heavy in vector loads and stores (`lvx`/`stvx`) is slow.
- **Cause:** `[u8; 16]::reverse()` and byte-by-byte loops stay 16 single-byte moves at the guest
  opt-level, and they block store forwarding. The first title gained 13% on its main thread with one
  SSSE3 shuffle (`pshufb`) for the 16-byte and 8×16-bit swaps.
- **Where:** fixed: `abi::mem::rev16`/`rev16x8`, used by `ldv`/`stv` and the `g8`/`g16` lane helpers.
  Check new hot helpers in `perf annotate` the same way.

### Timebase rate
- **Symptom:** the game runs too fast or too slow, or timeouts fire wrong.
- **Cause:** `mftb` and `KeQueryPerformanceFrequency` must agree (49.875 MHz).
- **Where:** `crates/abi` (mftb helper), `kernel/` time imports.

## Kernel and XAM

### NtSuspendThread on the calling thread
- **Symptom:** a thread spins, and the log shows NtSuspendThread thousands of times.
- **Cause:** a thread suspends itself and expects to block until another thread resumes it. Logging
  and returning makes it a busy loop.
- **Where:** `kernel/thread.rs`: self-suspend must block until NtResumeThread.

### Processor number must follow affinity
- **Symptom:** the audio callback (or another worker pool) hangs and never returns.
- **Cause:** seen in one title: XAudio wakes one worker per hardware thread and they meet at a spin
  barrier indexed by the processor number at PCR+0x10C. If that number isn't the thread's affinity
  (ExCreateThread flags >> 24, KeSetAffinityThread), two workers share a slot and the barrier never
  completes. Interrupt callbacks must also write their cpu number to PCR+0x10C first.
  Even when it completes, two XAudio workers spinning at that barrier took ~25% of the CPU on a
  3-core host in the first title. A hook on the rendezvous function (it's xaudio.lib code, the same
  in every XAudio title; find its address per title) that spins briefly and then yields gave 164 →
  177 fps on 3 cores.
- **Where:** `kernel/thread.rs` (`set_affinity`), `apu/`.

### Free disk space truncated to 32 bits
- **Symptom:** "Not enough storage room" with plenty of space reported, so saving fails.
- **Cause:** seen in one title: the game kept only the low 32 bits of the device's u64 free-bytes
  value (`rlwinm r3,r3,0,0,31`). 8 GiB = 0x2_0000_0000 truncates to 0.
- **Where:** `xam.rs`, XamContentGetDeviceData / device data. Report sizes below 4 GiB (e.g. 3.75 GiB
  total, 3.5 GiB free).

### Content package names are checked
- **Symptom:** the game enumerates and opens a save package but says no data was found. Hand-made
  test saves are ignored.
- **Cause:** seen in one title: after the scan the game only reads a package whose file name
  (XCONTENT_DATA +0x108) equals one fixed string (e.g. `SystemData.bin`). Others are skipped.
- **Where:** `xam.rs` (packages are folders `<user>/content/<type:08X>/<name>/`). Let the game
  create its own save once, then copy that user dir for load tests.

### XamShowDeviceSelectorUI arguments
- **Symptom:** the save flow stalls after "select device", or memory near the XOVERLAPPED is
  corrupted.
- **Cause:** a wrong argument layout (seen: the device id written into the overlapped). The layout is
  user, content type, flags, u64 bytes, device-id pointer, overlapped.
- **Where:** `xam.rs`. Log r3–r10 of the first call and check against Xenia's xam sources.

### Achievements are unlocked through XMsgStartIORequest
- **Symptom:** no achievement ever unlocks, and there's no XamUserWriteAchievements import.
- **Cause:** XAPILIB's XUserWriteAchievements sends XGI message **0xB0008** via
  `XMsgStartIORequest(0xFB, 0xB0008, {count, XUSER_ACHIEVEMENT*})`, entries `{user u32, id u32}`.
  **0xB0025 is XSessionWriteStats** (leaderboards), not achievements: listening on it means no unlock
  from the game ever arrives (the first title shipped with that bug; found by reading the game's
  XUserWriteAchievements wrapper).
- **Where:** `xam.rs` message handler → `overlay::unlock_achievement`. The achievement list comes from
  the XDBF resource named after the title id. String tables are namespace 3, not 5 as some docs say.

### Critical sections inlined by the XDK
- **Symptom:** hangs in RtlEnterCriticalSection.
- **Cause:** the uncontended path may be inlined in game code (an interlocked increment of
  LockCount at +0x10). The runtime must use XAPI's big-endian layout (LockCount +0x10 = -1 when free,
  RecursionCount +0x14, OwningThread +0x18).
- **Where:** `kernel/sync.rs`.

### Test buffers smaller than the guest struct
- **Symptom:** a runtime test fails about one run in many, with corruption in an unrelated test's
  allocation.
- **Cause:** a test passed a 32-byte buffer to XGetVideoMode, but XVIDEO_MODE is 0x30 bytes. The
  import wrote 16 bytes into a neighbouring allocation.
- **Where:** tests that allocate guest buffers. Size them from the struct, and confirm the culprit
  with a gdb hardware watchpoint (`docs/workflow.md`). Run a suspect test 100+ times in a loop.

## Timing

### Loads finish faster than on the console
- **Symptom:** after a transition (seen: after a race) the screen stays black at full frame rate.
  The game draws only clears, and there's no file activity.
- **Cause:** seen in one title: the next screen's open command was posted once, the moment all
  screens finished loading. On disc that takes seconds, longer than the 60-frame fade-in. From SSD
  it took ~0.45 s, the receiving screen was still in its fade-in state (which ignores the command),
  and the command was lost.
- **Where:** find the state machine with `RECOMP_WATCH`/`RECOMP_PEEK`/`RECOMP_SAMPLE`.
  `RECOMP_DISC_MBPS=12` makes disc reads console-speed to confirm a timing race (it also hides it,
  but slows every load). Fix it **narrowly** in `crates/runtime/src/game/`: e.g. hold the trigger
  until the fade is over, behind `RECOMP_NO_GAME_FIXES`. Don't throttle globally. A wrapper on a
  function-table slot only catches indirect calls. If a direct `bl` to it exists or appears later,
  use a recompiler hook (`config/hooks.toml`).

## GPU

### Clears are draws
- **Symptom:** frames are presented (XE_SWAP at a steady rate) but stay black.
- **Cause:** D3D9 on the 360 clears EDRAM with a rectangle-list draw, not resolve-with-clear.
  Nothing shows until the draw path (shaders + renderer) works. That's expected at milestone I4.
- **Where:** `gpu/cp.rs`, `docs/plans/gpu.md`.

### Shader containers have unpatched vertex fetches
- **Symptom:** shaders translated from the game files' containers show vertex format 0, stride 0.
- **Cause:** D3D patches vfetch fields from the vertex declaration at bind time.
- **Where:** use microcode captured from IM_LOAD (`RECOMP_DUMP_SHADERS`) for real formats. The
  container corpus is for coverage only.

### Window-offset (predicated tiling) resolves must move the destination too
- **Symptom:** a horizontal band of the screen is black or duplicated (seen: rows 256–512 black,
  the bottom band repeating the top of the scene). Only scenes that render in tiles are affected.
- **Cause:** with predicated tiling the game renders a target in bands and resolves each with a
  window offset (0, −256·n). D3D also moves RB_COPY_DEST_BASE to the band's first row and shortens
  the height. Applying the offset to the source only puts each band at the wrong rows.
- **Where:** `gpu/resolve.rs`: the offset moves the rectangle, and that one rectangle is both the
  EDRAM source and the destination texels. Trace with `RECOMP_DUMP_RESOLVES` (band bases and heights)
  and `RECOMP_TRACE_PREDICATION`.

### 16-bit fixed resolves are unorm when sampled
- **Symptom:** washed-out, low-contrast image with a coloured floor (seen: a reddish haze over a
  whole race), with the post-processing chain losing brightness at each pass.
- **Cause:** k_16_16 / k_16_16_16_16 resolve destinations were packed snorm (x·32767) and sampled
  unorm (/65535), halving each round trip. The game resolves its HDR scene there with exp bias −3
  and multiplies by 8 when sampling, so it expects the identity.
- **Where:** `gpu/resolve.rs` + the resolve compute shader: pack these as unorm, like 8_8_8_8.
  Follow the chain with `RECOMP_DUMP_RESOLVES` and check the pass constants.

### Depth pre-pass and colour pass must use the same viewport
- **Symptom:** surfaces (seen: the road beside the car) flicker to black in single frames, with
  sharp triangle edges, in the same frames every run. MSAA, EDRAM and resolve switches don't change it.
- **Cause:** a depth-only pre-pass and the colour pass (depth func GEQUAL/EQUAL) computed the Vulkan
  viewport and NDC transform from different render-target sizes (depth target vs colour target).
  The pixel → NDC → pixel round trip rounded differently, depths differed by an ulp, and whole
  triangles failed the depth test against their own pre-pass.
- **Where:** `gpu/vk/mod.rs`: one viewport size for every draw (8192x8192, a power of two so the
  NDC scale is exact); the scissor clamps to the real target. To find it, force the failing draw's
  depth test to ALWAYS. If the bad frames go away, it's a depth mismatch.

### EDRAM formats alias
- **Symptom:** a resolve "as 16_16_16_16" or a gamma view reads stale data.
- **Cause:** 8_8_8_8_GAMMA, 2_10_10_10_AS_10_10_10_10 and 2_10_10_10_FLOAT_AS_16_16_16_16 share
  their base format's EDRAM bits. Key render targets by storage format.
- **Where:** `gpu/vk/mod.rs`, `docs/plans/gpu-renderer.md`.

### 24-bit unorm conversions in f32 are off by one
- **Symptom:** depth that should round-trip doesn't (EDRAM transfers, depth resolves).
- **Cause:** `u32(d × 16777215 + 0.5)` is wrong for a quarter of the 2^24 values because of f32
  rounding.
- **Where:** use the exact `to_unorm24`/`from_unorm24` helpers (exhaustively tested).

### GPU fences and resolves kill the frame rate
- **Symptom:** a 3D scene runs at a few fps, with hundreds of submits and waits per frame.
- **Cause:** D3D fences treated as submit + CPU wait. Compute resolves writing host memory across
  PCIe (~170 ms a frame).
- **Where:** `docs/plans/gpu-renderer.md`, "Batches and fences" and "Shadow": fences as
  `vkCmdUpdateBuffer`, timeline semaphores, device-local shadow, GPU untile.

### A wait for the GPU read pointer froze for a second at a time
- **Symptom:** the story froze for exactly 1 s, 28 times in a run; the attract mode never did.
- **Cause:** a short BlockUntilIdle (D3D mirror) waited for the CP's read position to *equal* the
  write position it saw. Another thread's commands followed in the same batch, the position jumped
  past, and the wait ran into its 1 s timeout.
- **Where:** `docs/plans/d3d-mirror.md`, "What the short idle relies on": a monotonic consumed
  counter compared "at or past", with a unit test. Test the story path, not only attract modes.

### D3D setters are inlined into the game
- **Symptom:** hooks on D3D `Set*` functions miss state changes.
- **Cause:** the XDK's headers inline many setters, which write the device's shadow state and
  dirty flags directly from game code.
- **Where:** `docs/plans/d3d-mirror.md`: read device state where it's used (the draw), not from
  setter calls.

### File reads into guest memory fail with EFAULT
- **Symptom:** a file read returns an error or short count, only after textures were drawn from
  that memory (loading a level the second time, a save over a texture buffer).
- **Cause:** write tracking keeps texture pages read-only. A CPU store faults and is handled, but a
  syscall writing the page (`read()`, `pread()`) gets EFAULT instead.
- **Where:** `kernel/file.rs` reads through a host buffer and copies. Any new import that has the
  kernel write guest memory directly needs the same, or `watch::` opening the range first.

### A log write stalled the command processor
- **Symptom:** a dropped frame every ~30 s at 60 fps and up, with nothing in the frame's work.
- **Cause:** the CP logs a line per frame; a `write()` into a log page under writeback blocked it
  ~22 ms.
- **Where:** fixed: `log.rs` buffers file lines in memory and a `log` thread writes them every 50 ms
  (`log::flush` at once). Keep file I/O off the CP, render and audio threads in new code too.

### Two Vulkan devices created at once
- **Symptom:** a segfault inside the driver at startup.
- **Cause:** the window's and the renderer's devices were created concurrently.
- **Where:** `gpu::VULKAN_INIT` serialises them.

### AMD: Mesa's shader compiler divides by zero on rect lists
- **Symptom:** SIGFPE inside RADV/ACO (the game dies at startup or at the first rect-list draw) on
  RDNA 2-4, the Steam Deck included. NVIDIA is fine.
- **Cause:** Mesa 26.3 sizes an NGG geometry-shader workgroup to fill the 64 KiB of LDS exactly when
  the sizes divide, then counts the GS scratch twice: 4 bytes over, and ACO divides by zero. The
  rect-list geometry shader passed all 16 interpolators (17 outputs), which hits it with 5 VS outputs.
- **Where:** fixed: `vk/spirv.rs` builds one geometry shader per interpolator count, padding the
  output counts that would fill LDS exactly (13-15 → 16, 16 → 22). Reproduce RADV compiles without
  AMD hardware: build Mesa with `-Dtools=drm-shim`, then run with
  `LD_PRELOAD=.../libamdgpu_noop_drm_shim.so AMDGPU_GPU_ID=gfx1201` (RDNA 4).

### AMD: guest physical memory can't be imported
- **Symptom:** on RADV the log says guest physical memory is "mirrored", menus run at ~15 fps,
  resolves go through the CPU and MSAA is off.
- **Cause:** amdgpu imports only anonymous memory as a host pointer (Mesa asks for
  `AMDGPU_GEM_USERPTR_ANONONLY`), and the physical windows are a shared memfd, so
  `VK_EXT_external_memory_host` fails.
- **Where:** fixed: `vk/physical.rs`. With an AMD GPU present, a short-lived Vulkan device allocates
  the 512 MiB as exportable host-cached memory before guest code runs, the platform maps its dma-buf
  into the windows, and the renderer imports it. `RECOMP_PHYSICAL_DMABUF=0` off, `=1` on any driver
  (testing on NVIDIA). Anything that mprotects the windows (write tracking) works on that mapping too.

### naga and texture/sampler bindings
- **Symptom:** naga rejects host WGSL.
- **Cause:** a texture and a sampler can't share a binding in WGSL.
- **Where:** host shaders declare samplers at 128+s and remap them with `spv::Options::binding_map`.
  xenos merges translated ones in a SPIR-V post-pass.

## Audio

### XMA hardware registers are trapped
- **Symptom:** music and sounds are silent with no XMA* imports besides Create/ReleaseContext, or
  audio drops when register writes come back to back.
- **Cause:** the game's audio HAL drives the XMA block directly. It writes one bit per context to
  the kick (0x650+), lock (0x690+) and clear (0x6A0+) registers and polls 0x606. The runtime keeps the
  register page (guest 0x7FEA1000) PROT_NONE. The SIGSEGV handler opens it and sets the trap flag, the
  instruction runs once, and the SIGTRAP handler turns the writes into commands and closes the page.
  This is Linux x86-64 only. `RECOMP_XMA_POLL=1` polls instead (slower, can miss writes).
- **Limits of the trap:** while the page is open for the single step, another thread's store to it
  goes through unseen (the first title had fewer locks than kicks until the trap was replaced). A
  Windows build needs the same thing in a vectored exception handler. The first title replaced the
  trap with hooks on XAudio's six HAL functions that write those registers, calling the decoder
  directly: no page, no race, locks matched kicks. Their addresses are per title (xaudio.lib code,
  find them by byte pattern or from the register writes). Do that once audio works.
- **Where:** `apu/xma.rs`. Under gdb, use `RECOMP_XMA_POLL=1`.

### Closing the window crashed in SDL's audio
- **Symptom:** SIGSEGV or SIGABRT in `SDL_GetAudioStreamQueued` when the window closes (1 in 21
  windowed exits in the first title).
- **Cause:** dropping the window quits SDL, audio included, while the XAudio thread still asks its
  stream how much is queued.
- **Where:** fixed: `lib.rs` calls `apu::shutdown()` (destroys the stream under the lock the audio
  thread uses) before the window drops. Anything else that holds SDL objects needs the same.

## Input and overlay

### Back+Start needs a held press
- **Symptom:** "Back+Start doesn't open the overlay" while F1 works.
- **Cause:** the combo must be held 0.5 s (so normal in-game use of the buttons doesn't toggle it).
  Taps of 130–230 ms are ignored by design. Separately, OS key repeat on a held F1 toggled the panel
  at each repeat (now swallowed).
- **Where:** `overlay/mod.rs`. Ask for a run with `RECOMP_LOG_PAD=1`: it logs the pad mapping,
  every button change and "released before 500 ms".
