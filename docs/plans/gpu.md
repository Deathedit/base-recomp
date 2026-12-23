# Draw path: contract between the shader translator and the renderer

Goal: render the game's draws on the host GPU. The reference for shader semantics is
hedge-dev/XenosRecomp (MIT): `shader_code.h` (microcode bitfields), `shader_recompiler.cpp`
(fetch/ALU/control-flow semantics), `shader_common.h`. We port the logic to Rust; we don't link to
it or run it.

## Streams
- **Shaders** (`crates/xenos`): `xenos::translate(ucode, stage, opts) -> Translated { spirv, info, wgsl }`.
  Takes raw microcode (from IM_LOAD), not D3D containers. Emits WGSL
  (`diagnostic(off, derivative_uniformity);`) and compiles it with naga (wgsl-in → validate → spv-out).
  Test corpus: the game's D3DX shader containers (search the game files for `*.xpu`/`*.xvu` or
  similar; container format: XenosRecomp `shader.h`, parsed only to extract microcode) plus microcode
  dumped by the runtime (`RECOMP_DUMP_SHADERS=dir`). Corpus tests read the game folder from the
  environment and skip without it.
- **Renderer** (`crates/runtime/src/gpu/`): register state, shader capture and the translation cache,
  draws, EDRAM render targets as Vulkan images, resolves, clears, textures, present. See
  `gpu-renderer.md`.

## Binding layout (both stages; see `crates/xenos/src/lib.rs` `binding`)
| set.binding | what |
|---|---|
| 0.0 | storage buffer `array<u32>`: guest physical memory (512 MiB), raw bytes (GPU-endian) |
| 0.1 | uniform `array<vec4<f32>,512>` float constants: VS 0..255, PS 256..511 |
| 0.2 | uniform bool (8 u32) + loop (32 u32) constants |
| 0.3 | uniform `array<vec4<u32>,48>`: 192 fetch-constant dwords (0x4800..) |
| 0.4 | uniform `SystemConstants` (below) |
| 1.s | combined image sampler for texture fetch slot s (1D/2D); 1.(32+s) 3D; 1.(64+s) cube |

- **Vertex fetch happens in the shader.** vfetch reads the fetch constant from 0.3 (address in
  dword0 bits 2..31 <<2, endian in dword1 bits 0..1, size), loads words from 0.0, swaps them per the
  endian field, and decodes the instruction's format (32/16/8-bit, 2_10_10_10, 10_11_11, 11_11_10,
  half floats, ...) with signed/normalized/exp_adjust. So pipelines don't depend on the vertex layout.
  The renderer binds no vertex buffers and draws with `vertex_index` = the guest index value.
- **Textures** are real Vulkan images from the renderer's texture cache, so the GPU filters. tfetch →
  `textureSample*` on binding (TEX_SET, slot / 32+slot / 64+slot).
- **Interfaces:** the VS exports interpolator registers o0..o15 as `@location(i)` (all 16, zero-filled
  if unwritten), position through `@builtin(position)` using the SystemConstants formula, and point
  size from the system constant. The PS reads interpolators r0..r(n-1) from `@location(i)` and writes
  oC0..oC3 at `@location(0..3)` and oDepth as frag_depth. Alpha test and kill → discard.
  The rect-list geometry shader passes only the draw's `interpolator_count`, not all 16
  (`spirv::rect_list_geometry_shader(n)`, one module per count): passing 16 crashes Mesa's shader
  compiler on AMD (`docs/pitfalls.md`, "AMD").
- **Physical memory on the GPU**: preferably the guest physical mapping (0xA0000000 window, 512 MiB,
  memfd MAP_SHARED) imported with VK_EXT_external_memory_host as one buffer (zero copy, and GPU
  writes from resolves are visible to the CPU). On AMD (RADV) that import fails, so the windows map
  the driver's own dma-buf instead and the renderer imports that (`vk/physical.rs`). Fallback: a
  device-local mirror the renderer updates for the ranges a draw reads.

## SystemConstants (std140, 160 bytes)
ndc scale/offset, alpha test, point size, target size, `flags`, `_pad` (free for host shaders;
translated shaders never read it), `color_exp_scale: [f32; 4]` (oC i × 2^RB_COLOR_INFO exp bias),
`color_clamp: [[f32; 4]; 4]` (per target: rgb min, rgb max, alpha min, alpha max of the EDRAM format;
±f32::MAX = none), `point_size_xy: [f32; 2]` (PA_SU_POINT_SIZE in pixels), `point_minmax: [f32; 2]`
(PA_SU_POINT_MINMAX). `SystemConstants::default()` means "no transform" (scale 1, no clamp, 1x1
points), not all zeros.
- `flags |= FLAG_TEXTURE_SIGNS (2)`: the shader applies fetch-constant sign modes 2 (biased) and 3
  (gamma) itself, after the swizzle. The renderer sets it when a bound texture uses them.

## Options and info
- `xenos::Options` must stay `Hash + Eq` (it's the translation cache key).
- `Options::ps_dropped_outputs: u8`: oC i with bit i set isn't exported (no attachment bound). The
  alpha test on oC0 still runs.
- `Options::vs_point_sprite`: a VS variant for point lists drawn as triangle lists over vertex indices
  `guest index << 2 | corner`. The corner goes to `POINT_COORD_LOCATION` (17). `Options::ps_point_coord`:
  the PS reads it into param_gen z/w.
- `ShaderInfo`: interpolator and colour-target use, vertex fetches, `float_constants` (the `fc`
  range read, [lo, hi); a relative read takes the stage's whole 256), `notes` (per-shader
  approximations). `translate_wgsl()` gives WGSL without compiling it.
- `interpolator_count` = SQ_PROGRAM_CNTL vs_export_count + 1 (xenos writes all 16 anyway).
- vfetch constant select 3 (invalid) clamps to constant 95.

## Implementation notes
- WGSL samplers are emitted in set 2 and merged into the set-1 combined image samplers by a SPIR-V
  post-pass. VS location 16 becomes PointSize. The SPIR-V delivered matches the table above.
- Host-written WGSL (resolve compute, test shaders) puts samplers at binding 128+s and remaps them
  with naga's `spv::Options::binding_map`.
- PS bool/loop constants are numbered absolutely in the microcode (e.g. b208, i16): the shader indexes
  the 0x4900/0x4908 register blocks directly, without a stage offset.
- Container microcode has unpatched vfetch fields (format 0). Real formats come from IM_LOAD captures.
- **Control flow:** shaders without loops, calls or backward jumps are emitted as nested `if` /
  `if … else` (a then-block ending in an unconditional jump past an else block is an else). Anything
  else falls back to a `loop { switch pc }` dispatch, which is correct but costs GPU time in heavy
  pixel shaders: in the first title one lit material (16 shadow-map taps) using the dispatch loop
  made 7% of race frames miss 240 fps (p99 11 → 4.6 ms once it was if/else). Of the first title's
  78 container shaders, 20 still use the dispatch loop. Check a slow GPU pass's shaders with
  `xenos-dis` before blaming the driver.
- Known approximations (reported in `ShaderInfo::notes`): memexport ignored; VS kill-vertex and edge
  flag ignored; interpolators always perspective; getCompTexLOD from derivatives; getWeights 0 for
  cube; getBCF 0; call stack 4 deep.

## Changing the contract
Additions go in a dated section here ("Additions from the <stream> stream"), written by the stream
that needs them and agreed with the coordinator before the other side relies on them.
