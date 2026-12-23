# The renderer: `crates/runtime/src/gpu/`

> **Route:** the D3D mirror (`d3d-mirror.md`) is the default; it isn't in the skeleton yet. Until
> it's built this renderer draws everything from PM4. The EDRAM overlap/transfer machinery, CPU
> resolve copies and CPU swap untiling below are bring-up code and the reference while the mirror is
> built, not where a new title should spend its time; the first title deleted them once the mirror
> covered draws, clears, resolves, fences and swaps (`d3d-mirror.md` steps 8-11).

The host half of the draw path (contract: `gpu.md`, shader API: `crates/xenos/src/lib.rs`). The command
processor (`cp.rs`) captures shaders and decodes draws, then hands every draw and resolve to a
`Backend`, the Vulkan renderer (`vk/`). Without a renderer (tests, `RECOMP_NO_RENDERER`, no Vulkan),
draws are counted and skipped, and resolves fill their destination with the last clear.

## Modules
| file | what |
|---|---|
| `regs.rs` | register numbers (Xenia `register_table.inc`; check against the game's writes) and decoders: surface/colour/depth info, scissor, window offset, VTE, SC mode, depth/blend/colour control, copy control/dest, shader options, vertex fetch, `ndc_transform` |
| `draw.rs` | DRAW_INDX(_2) packets, index reading (DMA with endian / auto / immediate), reset index, primitive expansion, point-sprite indices |
| `shader.rs` | IM_LOAD / IM_LOAD_IMMEDIATE capture by FNV-1a hash, `RECOMP_DUMP_SHADERS`, the translation cache (hash, stage, `xenos::Options`) |
| `texture.rs` | texture fetch constants, Xenos formats → host formats, the memory layout (mips, packed mip tails, cube faces, stacked and tiled 3D), CPU untile + convert, content hash |
| `watch.rs` | write tracking: which guest pages the CPU or GPU wrote since a generation (page protection; below) |
| `resolve.rs` | resolve rectangle (vertex fetch 0's three corners + window offset), destination packing, tiling, endian, the CPU resolve |
| `tiling.rs` | Xenos 2D tiling, GPU endian swaps |
| `vd.rs` | the Vd* imports, the VdSwap packet |
| `window.rs` | SDL3 window, ash swapchain, the keyboard pad, the overlay pass |
| `vk/device.rs` | the renderer's own instance/device (no surface), guest physical memory import, images, host buffers |
| `vk/mod.rs` | the `Backend`: render targets, pipelines, passes, uniforms, textures, samplers, resolves, submits |
| `vk/edram.rs` | EDRAM overlaps between render-target images: tile ranges, write order, tile copies, transfers across formats/sample counts through an EDRAM-layout buffer |
| `vk/debug.rs` | `RECOMP_DUMP_RESOLVES`: one frame's draws/resolves traced, resolve sources dumped as PFM/PPM |
| `vk/spirv.rs` | hand-assembled SPIR-V geometry shader for rectangle lists |
| `vk/host_shaders.rs` | WGSL → SPIR-V (naga): colour/depth resolve compute shaders (1x and multisampled), EDRAM store/load transfer shaders, the texture untile shader, the `RECOMP_TEST_SHADERS` shaders |

## Design
- **Threads.** The renderer lives on the CP thread and owns its own Vulkan device. The window keeps
  its own device and swapchain, so the window thread never waits on rendering. XE_SWAP untiles the
  front buffer from guest memory (resolves have written it), so `RECOMP_DUMP_FRAMES` works the same
  with or without the renderer. The two devices are created under one lock (`gpu::VULKAN_INIT`)
  because concurrent creation crashed the driver.
- **Batches and fences.** Command buffers are submitted without waiting and signal a timeline
  semaphore. Each batch remembers its value, its descriptor pools and where it left the upload ring
  (256 MiB, circular), and they're reclaimed once the timeline passes it. D3D fences the CPU can see
  (EVENT_WRITE_SHD, the scratch write-back, MEM_WRITE, REG_TO_MEM, COND_WRITE's write, the RPTR
  write-back) are written into the imported guest memory (`vkCmdUpdateBuffer`) **at the end of the
  batch**, after one barrier, not where they occur: each one in place broke the render pass with two
  full barriers (~600 a race frame in the first title: GPU 11.4 → 7.5 ms a frame). A fence that lands
  later is still correct, and the CPU can't see it before the submit anyway. The CP kicks (submits without waiting) after each ring chunk
  and when a WAIT_REG_MEM first fails. The CPU only waits where it needs GPU results: a texture whose
  range a pending resolve writes (when the GPU path can't take it), CPU readback resolves, INTERRUPT,
  COND_WRITE polling memory, and XE_SWAP.
- **Shadow.** Compute writing straight into host memory crosses PCIe (~170 ms a frame in one
  title). So resolves write a device-local copy of guest memory (512 MiB), then copy the destination
  span to guest memory with one `vkCmdCopyBuffer`. Textures that this frame's resolves wrote are
  untiled from the shadow by a compute shader, without a CPU wait or hash.
- **Guest memory.** Imported with VK_EXT_external_memory_host as one 512 MiB storage buffer (set 0
  binding 0). Fallback (`RECOMP_NO_HOST_IMPORT`, or a driver that refuses): a host-visible mirror
  filled per draw with the vertex fetch ranges listed in `ShaderInfo`.
- **Render targets** are images keyed by (EDRAM base, pitch, storage format, MSAA), in pixels with
  the guest's sample count, with the height taken from the EDRAM space left after the base (≤ 4096).
  Everything stays in `GENERAL` layout, and a coarse all-commands barrier separates passes, copies
  and dispatches. Formats: 8_8_8_8 → RGBA8, 2_10_10_10 → A2B10G10R10, 2_10_10_10_FLOAT and
  16_16_16_16_FLOAT → RGBA16F, 16_16(_16_16) → R32G32(B32A32) float (the ±32 fixed range fits; the PS
  clamps), 16_16_FLOAT, 32_FLOAT, 32_32_FLOAT. Depth: D24S8 → D24S8 (or D32S8), D24FS8 → D32_SFLOAT_S8.
  - **PS output transform**: oC i × 2^exp bias, clamped to the EDRAM format's range (7e3 rgb
    [0, 31.875], alpha [0, 1]; 16-bit fixed ±32) before blending.
  - **Aliasing**: the storage format folds 8_8_8_8_GAMMA, 2_10_10_10_AS_10_10_10_10 and
    2_10_10_10_FLOAT_AS_16_16_16_16 into their base format (as EDRAM and Xenia do).
  - **Overlaps** (`edram.rs`): when a pass or resolve uses a target whose EDRAM tiles a newer target
    covers, the newer tiles are copied in (same format and MSAA: `vkCmdCopyImage`, merged into
    rectangles). Otherwise they go through a **transfer**: a compute pass stores the newer target's
    samples as raw EDRAM words, then a per-sample fragment pass decodes them into the older target
    (depth via `frag_depth` and one draw per stencil bit). The bits are exact.
    `RECOMP_NO_EDRAM_TRANSFER=1` keeps only same-format copies, and `RECOMP_NO_EDRAM_SYNC=1` turns
    overlaps off.
  - **Gamma**: 8_8_8_8_GAMMA draws through an sRGB view (sRGB curve, an approximation of the Xenos
    piecewise-linear ramp).
  - **MSAA** is real. 2X/4X targets are 2/4-sample images. Guest 2X sample 0 (upper) = host
    sample 1, and 4X is identity. Resolves read the samples copy_sample_select picks: colour averages
    them, depth/stencil takes the lowest. Clears are `vkCmdClearAttachments` limited to the cleared
    rectangle. `RECOMP_MSAA=0` makes MSAA targets 1x images.
- **Draws.** Colour target i is bound when RB_COLOR_MASK enables it and the PS writes oC i; depth
  when z or stencil is enabled. Draws that bind nothing count as no-ops. Pipelines are keyed by shader
  ids + topology + target formats + write masks + RB_BLENDCONTROL. Viewport, scissor, blend constants,
  cull, front face, depth/stencil state and depth bias are dynamic. **Every draw uses one Vulkan
  viewport size** (8192x8192 when the device allows it: a power of two, so the NDC scale is exact).
  `ndc_scale/ndc_offset` map the Xenos viewport (VTE enables), window offset and the D3D9 half pixel
  (PA_SU_VTX_CNTL pix_center 0) into it, without a y flip. The scissor clamps to the real target. Sizing
  the viewport per target made depth pre-pass and colour pass disagree (see `docs/pitfalls.md`).
- **Per-draw cost on the CP** (the CP, not the GPU, limits high frame rates):
  - **Index cache** (`vk/index_cache.rs`): final index lists (endian, offset, restart, expanded
    primitives) stay in a 64 MB buffer, keyed by everything those steps read, until the game writes
    a page of their range (write tracking). D3D's ring and packet indices go through the upload ring;
    a list whose range was written stays uncached for 300 frames. The index buffer is bound once per
    command buffer. `RECOMP_INDEX_CACHE=0` off.
  - **State skipping**: a draw binds and sets only what differs from the previous draw in the same
    command buffer (forgotten at a new one and after the EDRAM load pass). `RECOMP_STATE_SKIP=0` off.
  - **Constants** (`cp::ConstGens`, `cp::CONST_BLOCKS`): constant packets write straight into the
    register file and bump a counter per block (floats, bools, fetch); an uploaded block is reused
    while its counter holds. Only the float constants the draw's shaders read are uploaded
    (`ShaderInfo::float_constants`, one range per shader; per-constant masks were slower).
    `RECOMP_CONST_RANGES=0` uploads whole blocks; `RECOMP_CONST_POISON=1` fills the skipped
    constants with NaN, so a shader reading one shows.
  - **Memos**: the last draw's shaders and pipeline (`ShaderMemo`, borrowed, no `Arc` clones: a
    locked instruction on the CP waits for its earlier write-combined stores), a texture's layout
    and ranges per fetch constant, and the texture lookup itself within a frame (dropped by a
    resolve over its ranges; `RECOMP_TEX_MEMO=0` off). IM_LOAD sources are watched, so a repeat
    load with nothing written skips the byte compare.
  - **Texture sets** (set 1) are keyed by the draw's textures and written with only those bindings
    (descriptorBindingPartiallyBound; `RECOMP_PARTIAL_SET1=0` writes all 96). They come from pools
    of their own and stay cached across batches; 4,096 cached sets retire them all with the batch
    being recorded (`RECOMP_SET1_KEEP=0`: cleared at each submit).
  - **PM4 reads** wrap by a compare, not a division per dword.
- **Primitives.** Indices are converted on the CPU to u32 (offset, reset → 0xFFFFFFFF). Fans,
  polygons, quad lists/strips and line loops become lists; strips use primitive restart. Rectangle
  lists draw as triangle lists through `spirv::rect_list_geometry_shader(n)`, one per interpolator
  count (see `docs/pitfalls.md`, "AMD"). Point lists draw as
  sprites without a geometry shader (`i << 2 | corner`, `xenos::Options::vs_point_sprite`).
- **Polygon offset**: PA_SU_POLY_OFFSET_* with the SC mode enables, as Vulkan depth bias (constant =
  offset × 2^24, slope = scale / 16; one bias for both faces).
- **Textures**: keyed by base/mip address/format/size/pitch/tiling/endian/dimension/sign, with every
  level (power-of-two mip sizes, packed mip tails, 4 KiB slices). 2D, stacked, cube and tiled 3D.
  They're checked again only when a page of their range was written since their last check (write
  tracking, `gpu/watch.rs`, below); textures the CPU rewrites at three checks in a row go back to
  hashing once per frame for 300 frames. If resolved this frame,
  they're untiled on the GPU from the shadow; otherwise untiled and converted on the CPU and uploaded.
  Formats: 8, 8_8, 8_8_8_8, 5_6_5, 1_5_5_5, 6_5_5, 4_4_4_4, 2_10_10_10, 10_11_11, 11_11_10 (and _AS_16),
  16(_16(_16_16)) (+float), 32 floats, DXT1/2_3/4_5 → BC1-3, DXN → BC5, DXT3A → R8, DXT5A → BC4,
  CTX1 → RG8, 4:2:2 → RGBA8, 24_8(_FLOAT) → R32F. Sign mode 1 picks the SNORM host format; modes 2/3
  go to the shader (`FLAG_TEXTURE_SIGNS`). The fetch-constant swizzle becomes the image view's
  component mapping. Set 1 holds 96 combined image samplers; unused slots stay unwritten when the
  device has descriptorBindingPartiallyBound, otherwise they hold dummy images, as does a dimension
  mismatch (logged once).
- **Resolves.** The rectangle comes from vertex fetch 0 (three screen-space corners, half pixel
  undone, top-left rule) and is **moved by the window offset**. That one rectangle is both the source
  in the render target and the destination relative to RB_COPY_DEST_BASE (with predicated tiling, D3D
  moves the base to each band's first row). With the import, a compute shader packs every destination
  format (8/16 bpp: one invocation per word, keeping the bits outside the rectangle), tiles, swaps
  and writes the shadow. **16-bit fixed destinations (k_16_16, k_16_16_16_16) are unorm.** 8/16 bpp
  tiled surfaces interleave 32-row tile rows unless the pitch is a multiple of 128/64 texels. Depth
  resolves write the 32-bit EDRAM word (24-bit unorm or 20e4 << 8 | stencil). Otherwise (mirror path)
  the region is read back and converted on the CPU. Clears after the copy use RB_COLOR_CLEAR /
  RB_DEPTH_CLEAR in the target's format.

## Environment
- `RECOMP_DUMP_SHADERS=dir`: `vs_/ps_<hash>.bin` (host-order u32 microcode) and the translated `.wgsl`.
- `RECOMP_LOG_DRAWS=N`: the register state of the first N draws/resolves.
- `RECOMP_TEST_SHADERS=1`: built-in shaders instead of translation; `RECOMP_TEST_COLOR=r,g,b,a`
  paints rectangle lists (proves clear → target → resolve → present).
- `RECOMP_VK_VALIDATION=1`: the Khronos validation layer. Fallbacks: `RECOMP_NO_RENDERER`,
  `RECOMP_NO_HOST_IMPORT`, `RECOMP_CPU_RESOLVE`, `RECOMP_NO_EDRAM_SYNC`, `RECOMP_NO_EDRAM_TRANSFER`,
  `RECOMP_MSAA=0`.
- `RECOMP_DUMP_RESOLVES=dir[:frame[-last]]` (default frame 1800): the frame's draws and resolves in
  the log, and each resolve's source as `NNN_fmtF_WxH.pfm` + `.ppm`. Each dump waits for the GPU.
- `RECOMP_TRACE_PREDICATION=frame`: every predicated PM4 packet of that frame with the bin mask/select.
- Per-draw switches (each off restores the slower path, for bisecting): `RECOMP_INDEX_CACHE=0`,
  `RECOMP_STATE_SKIP=0`, `RECOMP_TEX_MEMO=0`, `RECOMP_CONST_RANGES=0`, `RECOMP_PARTIAL_SET1=0`,
  `RECOMP_SET1_KEEP=0`; `RECOMP_CONST_POISON=1` shows shaders reading constants outside their range.

## Reference numbers (first title, RTX 5080)
A 3D race scene with ~1,600–2,600 draws and ~26 resolves a frame ran at 30 fps (the game's cap), with
4–6 submits, 0 CPU waits and ~11–13 ms of CP time a frame. Before the fence/shadow/untile work it ran
at 4.5 fps. Deferred fences and the cheaper draws (whole-dword index reads, constants compared and
uploaded straight from the register file, set 1 keyed by its textures, FxHash maps, IM_LOAD reused
by source address, the swap's untile a dword at a time) took the CP from 13.4 to 6.9 ms a frame at
60 fps. At a 240 limit the per-draw work above (index cache, state skipping, constants by counter
and range, memos, cached texture sets, PM4 wrap) took race frames from ~118 to ~237 frames/s, and
the CP from 5.65 to ~1.7 ms a race frame; what's left there is the driver (~31%: descriptor binds,
draws, pipeline binds) and PM4 decoding (~13%). Record your title's numbers in `docs/notes.md`.

## Write tracking (`gpu/watch.rs`)
- Pages of a checked texture are made read-only in all three physical windows (take a generation
  snapshot, protect, then read, so a store during the read is never lost).
- The first CPU write faults: the SIGSEGV handler (Windows: a vectored exception handler) marks the
  page with a new generation, opens it in every window and returns, so the store runs again. Any
  thread, guest or host. A fault on a page another thread opened moments ago is retried; any other
  fault goes to the previous handler.
- GPU writes (resolves, fences) don't fault: the renderer marks their ranges (`mark_written`).
- `read()` into a closed page fails with EFAULT instead of faulting, so kernel file reads go through
  a host buffer (`kernel/file.rs`). Any new syscall that writes guest memory needs the same.
- `RECOMP_TEXTURE_WATCH=0` hashes every texture every frame instead (for comparison). The renderer's
  frame line counts clean textures, protect time and faults.
- First title, attract race at 60: textures 4.2 → 0.15 ms a frame, CP busy 17.3 → 13.4 ms.

## Left (known gaps)
- 1D textures as 2D; mixed per-component signs; DXT3A_AS_1_1_1_1 and other rare formats (logged).
- MSAA: the CPU readback resolve skips multisampled sources; sample positions are Vulkan's standard
  ones, not the Xenos pattern.
- EDRAM transfers: 64 bpp depth and 8/16 bpp EDRAM formats; partially covered tile rows redraw the
  whole row range; Xenos gamma ramp (sRGB now).
- 16-bit fixed destinations are unorm: a game that resolves negative values for signed sampling
  would get 0.
- Depth resolves to non-32 bpp formats; alpha-to-mask, user clip planes, flat interpolation,
  memexport; point sprites never verified on screen.
- Pipeline creation on the CP thread (no `VkPipelineCache`).
