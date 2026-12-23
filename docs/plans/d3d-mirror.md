# The D3D mirror: the default graphics route

**Take this route for every title.** 360 games link Direct3D 9 statically, so the game's D3D is
recompiled guest code. It writes PM4 into a ring, and the command processor (`gpu/cp.rs`) plus the
renderer (`gpu/vk/`) emulate the GPU from it, EDRAM included. That works, but emulating the hardware
is the slow and hard path:
- EDRAM aliasing between render targets needs overlap copies and format transfers;
- every resolve is copied back to guest memory across PCIe;
- the swap untiles the front buffer on the CPU;
- D3D's BlockUntilIdle makes the game wait for the GPU every frame.

The game's D3D knows what each of these *means*. The mirror hooks D3D functions and lets the host
act on that meaning, one area at a time. Whatever isn't mirrored yet still goes through PM4, so the
game runs at every step.

**PM4 is the bring-up path and the reference, not a route to keep.** While the mirror is being built,
add a switch (`RECOMP_D3D_MIRROR=0`, then one per later step) and a check mode that runs both routes
and compares them. The end state is **one native route**: the first title deleted the PM4 decoder,
the EDRAM overlap and transfer code and every switch (~2,400 lines) once the mirror covered
everything (step 11 below). Keep a tagged commit that still has both routes and the check mode, for
telling a bug in the native route from an older one.

**Consequence for a new title:** you still need the PM4 command processor and renderer for draws
(until step 6), but don't sink time into EDRAM emulation features (overlap copies, transfers across
formats, CPU resolves, CPU untile on swap). Get the draws right through PM4, then do the mirror steps
below. Treat EDRAM emulation as the fallback path.

**State of the skeleton:** the mirror isn't in this repository yet: no `d3d/` module and no
`RECOMP_D3D_MIRROR` switch exist until you write them. It was built for the first title after the
skeleton was made. This document is the design and the order to build it in; the pieces to write are
listed under each step.

## Results on the first title (RTX 5080, a 3D race, ~2100 draws and ~26 resolves a frame)
| | PM4 only | mirror steps 1-5 | + CP-side work (below) |
|---|---|---|---|
| GPU per frame | 8.0 ms | 3.2 ms | 2.8 ms |
| command processor per frame | 6.9 ms | 5.8 ms | 3.3 ms |
| frame rate with 120 asked | 60 | 110 | 120 (full speed) |
| frame rate with 240 asked | - | 116 | 160-238 |

Later, with the draws, clears, resolves, fences and swaps native (steps 8-11): 10-11% less CP time
per draw and 6% less render-thread CPU than through PM4. Step 6 as a state copy gave nothing
measurable (below).

Frames stayed byte-identical to the mirror off at every step (checked as described under
"Checking a change").

## Step 0: find D3D in the image
Do this at milestone I2, when the Vd* sequence is being brought up.
- **Version.** `xdump`/`recomp-init` print the static libraries and their versions (`D3D9`, `XGRAPHC`
  ...). Write the D3D version in `docs/notes.md`; layouts and function lists differ between XDK
  versions.
- **Function addresses.** Two ways:
  - **Library matching (best).** If the user has the matching XDK locally, match the object code
    of its D3D library against the image: for each function in each COFF object, compare its
    instruction words with the relocated fields masked (branch targets, `lis`/`addi` immediates
    under a relocation), and accept unique matches. Keep the XDK and any output under `private/`.
    **Use only names, addresses and structure offsets. Never copy XDK code or headers into the
    repository.** Ask the user whether they have the XDK (`/start-recomp` asks).
  - **Anchors (without the XDK).** The callers of the Vd* imports (VdSwap's caller is
    D3DDevice_Swap's path; VdInitializeRingBuffer's is in device creation), the PM4 packets a
    function writes (XE_SWAP, EVENT_WRITE, the resolve's register block), and the call graph from
    them. Name only what you verified.
- Write the addresses with their names in `config/hooks.toml` and a symbol list in `private/` (for
  logs and back traces).

## How a call reaches the host
- `config/hooks.toml` lists the D3D functions. The recompiler emits each original as `orig_sub_X`
  and the runtime defines `sub_X`; a missing or duplicate hook fails the link. Regenerate
  `generated/` after changing the list.
- A `d3d/` module in the runtime: `mod.rs` (the switches), `hooks.rs` (a macro that defines
  `sub_X` and declares `orig_sub_X`, one block per function, in the order of `hooks.toml`),
  `guest.rs` (reading D3D's objects, surfaces, textures and the device, from guest memory; the
  offsets are per XDK version), `trace.rs` (`RECOMP_D3D_TRACE=frame[-frame]`: a frame's calls with
  arguments and caller, frames counted by Swap).
- **Read state at the draw, not from setters.** D3D's setters are often inlined into the game and
  write the device's shadow state and dirty flags directly, so hooking `Set*` functions misses
  calls. Read the device state when it's used.
- **Ordering with PM4.** The CP runs behind the CPU. A hook that changes what the GPU side does must
  take effect at the right point of the command stream: either through state the CP reads when it
  gets there, or by writing a marker packet where D3D would have written its own packets, which the
  CP turns into the host command.

A useful first hook list (names as in the XDK): CDevice::BlockOnFence, D3DDevice_BlockUntilIdle,
D3DDevice_Clear(F), D3DDevice_Swap, D3DDevice_SynchronizeToPresentationInterval,
D3DDevice_SetRenderTarget, D3DDevice_SetDepthStencilSurface, D3DDevice_Resolve, LockSurface (or
the lock path of textures/surfaces), D3DDevice_CreateTexture/CreateSurface, DestroyResource,
SetPending_* (shaders and state), the Draw/Begin*Vertices family, SetPredication,
BeginTiling/EndTiling. Start with trace-only hooks and read a frame's trace before changing
anything: it shows the passes (set targets, clear, draw, resolve), which surfaces overlap and who
reads what.

## Prerequisite: write tracking
Several steps need to know whether the CPU wrote a guest range since some point. The skeleton has
it (`gpu/watch.rs`, used by the texture cache); the mirror steps add callers. How it works:
- Physical memory is one memfd mapped at several windows (A0/C0/E0000000), so a range is
  mprotect'ed read-only in **all** windows once its contents have been read: take a generation
  snapshot, protect, then read, so a store during the read is never lost.
- The SIGSEGV handler (chained to the previous handler, on the alternate stack) opens the faulting
  page in all windows under a spinlock, records the global generation for it and returns, so the
  store runs again. A fault on a page another thread just opened is retried; a fault we don't own
  goes to the previous handler.
- GPU writes (resolves, fence writes) mark pages without changing protection.
- Kernel file reads into guest memory go through a host buffer: `read()` into a protected page fails
  with EFAULT instead of faulting.
- On AMD the physical windows map the GPU driver's dma-buf instead of a memfd (`gpu/vk/physical.rs`,
  `docs/pitfalls.md` "AMD"). mprotect works on that mapping the same way; protect all windows.
- `written_since(start, end, generation)` answers "did anyone write this since then".
- A range rewritten at several checks in a row (streamed or animated textures) goes back to hashing
  for a while, so it doesn't fault every frame.

This also makes texture checks nearly free: the first title's per-frame texture cost fell from
4.2 ms to 0.15 ms with it.

## Steps
1. **Hooks and the call trace.** Trace-only hooks for the list above; `RECOMP_D3D_TRACE`.
2. **Surfaces are independent images.** With the mirror on, render targets don't alias through
   EDRAM: no overlap copies or format transfers (the renderer's EDRAM sync does nothing). Check
   first, with the trace, that no pass reads what another surface left in EDRAM. In the first title
   ~15 passes a frame overlapped in EDRAM, and none read another's leftovers.
3. **Resolves stay on the GPU** ("lazy" resolves, `vk/lazy.rs`). A resolve writes the device-local
   shadow of guest memory and the range is remembered; textures over it load from the shadow. Guest
   memory is written only when the CPU needs the bytes: the LockSurface hook, a swap the GPU can't
   present, a texture the GPU path can't load. The range is then eager (copied at once) from then on.
   Its pages are write-protected, so a page the CPU wrote after the resolve is never overwritten
   later.
4. **Swap untiles on the GPU** (`vk/present.rs`). The GPU untiles the front buffer from the shadow
   into one of a few host-visible buffers. The CP doesn't wait; whoever shows the frame (the window,
   frame dumps) waits for that buffer's GPU work.
5. **Short idle.** The BlockUntilIdle hook kicks D3D's buffer off, then waits until the command
   processor has *read* the commands (`gpu::wait_consumed`), not until the GPU has drawn them.
   `RECOMP_D3D_FULL_IDLE=1` waits as D3D does. See "What the short idle relies on".
6. **Device state copied natively** (the SetPending_* helpers in Rust, still writing PM4). Done on
   the first title, checked with a compare mode (0 differences in 25 M flushes), and **no fps gain**:
   the helpers left the render thread's profile, but the frame was limited by the CP's draw work and
   D3D's fence spin, not the state copy. Skip it; go to step 8, which replaces it.
7. **BeginTiling/EndTiling as one full-size pass** instead of predicated tiles. In the first title's
   tiled scenes: draws per frame 835 → 393, CP 2.3-3.3 → 0.9-1.6 ms, and at 2x and up the tiled
   scene renders at the chosen scale (each band had resolved to an offset into the texture, which
   loads at 1x). Pixels match in the first band; other bands differ by float rounding of the moved
   vertices. The target grows to the full height.

### Draws without PM4 (steps 8-11)
Nothing outside D3D's own functions writes GPU commands (check: search the generated code for ring
pushes and type-3 headers), so D3D's hooks can hand the host records instead of packets. Build each
step behind a switch with a **check mode**: run our version, undo it, let D3D run, and compare the
registers, shaders, draw packets and D3D's objects. Count every difference; don't move on until it's 0
over millions of draws on several routes (attract, story, free roam, high frame rates, MSAA).
8. **Draws.** The Draw*/Begin*Vertices hooks do D3D's flush themselves: changed registers, shaders to
   load and the draw go into a record in host memory, with a two-dword marker in D3D's ring that keeps
   the order with what is still PM4. Rewrite the shader flush in Rust; D3D's own patch functions (vertex
   declaration, pixel shader inputs) can still run. Cover clip planes, draws over 65,535 indices (split
   as D3D does) and segment kick-offs.
9. **Clears, resolves and tiled passes.** Rewrite Clear(F) and Resolve into one record each; drop the
   cache/coherency packets the CP ignores. Keep a hub's worker-queue tiled pass in the normal ring as
   one tile (step 7).
10. **Fences, callbacks, waits and swaps** as records, and submits hand over the records instead of the
    ring's write pointer. Now the CP decodes no PM4.
11. **One route.** Delete the PM4 decoder, the ring reader, `vk/edram.rs` and the switches. The
    renderer keeps its own typed state (targets, blend, depth, viewport...), decoded once when a
    record changes it, instead of decoding a 0x5000-register file every draw. D3D's ring stays: D3D
    hands out vertex memory from it and kicks off by how full it is (a record moves its pointer on, so a
    kick-off always has something to hand over).

Found on the way (each would hit any title):
- **Ring wrap hang.** With few commands in D3D's ring, vertex allocations that wrapped to its start can
  catch up with the GPU's last reported position, and D3D waits forever. Start the ring over early once
  wrapped data passes a limit (128 KB in the first title).
- **Record buffer looks full forever** if `kick` compares the reader with a write position from before
  its own kick-offs (which add records). Compare with the position after; log an error after 2 s
  without room instead of spinning silently.
- **Fence loss.** Allocating vertex memory inside a clear's or resolve's record can kick off and set a
  fence while the record is half written. Allocate first, then write the record.
- **SetShaderGPRAllocation** draws rectangles (24 per call in the first title, twice a frame) with zero
  corners, no colour mask and no depth: they show nothing. Keep only the setting.
- **Partial resolves must not make lazy ranges eager** (step 3): a resolve over part of its
  destination copies the lazy range it touches once; only a CPU read makes it eager. Otherwise reused
  resolve memory gets copied over PCIe every frame (first title: ~0.8 ms a frame at 2x, 174-201 →
  204-209 fps).
- **Two frames in flight.** D3D's StartNewSegment blocks on the Present it just issued, so the GPU
  idles while the game records the next frame. Hook BlockOnFence so that wait is on the Present before
  it (first title: GPU idle 0.9 → 0.35 ms a frame, +3-9% fps at 2x).
- **Size render targets by the game's surfaces.** Without EDRAM aliasing a target sized "rows below
  its base" can be 4096 rows. Record the tallest surface CreateSurface makes at each placement and
  use that (first title: race targets 823 → 308 MiB).
- **Not covered by the first title:** draws while D3D records a command buffer, and passes of several
  tiles. Count them as lost with one error in the log, so a title that uses them shows it at once.

## What the short idle relies on
Once the CP has caught up, the GPU still reads vertex buffers straight from guest memory (indices,
textures and constants were copied when the CP ran the draw). If the game rewrites a vertex buffer
right after BlockUntilIdle returns, the GPU could read the new data. Build a checker with the step
(`RECOMP_D3D_HAZARDS=1`, `vk/hazards.rs`): from each BlockUntilIdle until the frame's GPU work is
known done, write-protect what the recent draws read, and compare the contents of vertex ranges
whose pages were written.
- Leave D3D's own command ring out: D3D recycles it behind fences, and our fences are written by
  the GPU in order.
- First title, story playthrough up to the garage (5400 frames): pages were written in flight in
  1781 frames. They were textures (already copied) and two 120-byte vertex ranges whose contents
  never changed in ~1300 comparisons. Check your title the same way, on several routes.
- **Wait for the read pointer to be at or past the target, never equal.** Waiting for equality froze
  the first title's story for 1 s at a time: another thread's commands can follow in the same batch,
  so the pointer jumps past. Use a monotonic "consumed" counter. The attract mode never showed it;
  only the story did.

## Checking a change
- **Make runs repeatable.** A switch that makes guest time advance a fixed 1/60 s per Swap keeps the
  game's random state
  far more independent of host speed, so most runs dump the same frames. It isn't in the skeleton:
  write it as `RECOMP_FRAME_CLOCK=1` (KeQueryPerformanceCounter, the tick count and the system time
  advance per VdSwap instead of with the host clock). Loading still runs in real
  time, so a cutscene or race can start a frame earlier or later, and attract modes may pick random
  variants (the first title's race picked one of two colour filters per run).
- **Compare against two reference runs** with the mirror off before blaming a change. Compare
  consecutive frames with an offset search (the same image a frame or two apart is timing, not
  rendering), and perturb the reference (`taskset -c 0-3`) to see what timing alone changes.
- Check the story or main game path, not only the attract mode: the 1 s freeze above showed only in
  the story.
- Record before/after GPU ms, CP ms and fps, and how many frames were byte-identical, in
  `docs/notes.md`.

## After the mirror: the command processor's own cost
With the GPU at ~3 ms, the CP thread became the limit, because the render thread waits for it in
BlockUntilIdle every frame. Profile it per thread (`perf record -t <tid>`; per-thread CPU from
`/proc/<pid>/task/*/stat`). What helped on the first title (CP 5.65 → 3.3 ms a frame):
- **Index cache.** Keep each draw's final index list (endian swap, index offset, reset index,
  strips and rectangles expanded) in one GPU buffer, keyed by everything those steps read, until the
  game writes the source pages (write tracking). D3D's command ring and indices embedded in packets
  stay uncached. Bind the buffer once per command buffer and pass each draw's first index.
- **Skip state the previous draw already set.** Keep the last draw's pipeline, descriptor sets and
  offsets, index buffer and every dynamic state, and forget them at a new command buffer and after
  any other graphics recording in it.
- **No allocation per draw.** Memoise texture layouts per fetch constant; reuse per-draw lists.
- Keep switches for each (`=0` turns it off) and compare frames with them on and off.
