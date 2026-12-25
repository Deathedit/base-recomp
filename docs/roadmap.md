# Roadmap

Milestones in the order the first title reached them. Tick them per title, and link the
`docs/notes.md` section with the numbers. "Skeleton" means the code exists and worked for one
title, so for a new title the job is to verify it and fill the gaps.

## 0. Foundation (skeleton)
- [x] Workspace, `shell.nix`, toolchain pin, lld linking
- [x] ABI contract frozen (`docs/plans/abi.md`), `generated/guest-stub`
- [ ] `/start-recomp` done: `docs/project.md` filled, `config/game.toml` from `recomp-init`

## 1. XEX, decoder, analysis, recompiler (skeleton)
- [ ] `xdump game/default.xex`: header, pages, sections, imports all named, resources
- [ ] M1 decoder: `xdis <xex> hist`, 0 unknown opcodes (record words, opcodes used, VMX128 count)
- [ ] M2 analysis: functions (.pdata + discovered), helpers and setjmp/longjmp matched, jump tables
      resolved (0 unresolved table-like `bctr`), 0 non-zero words outside functions; data in code
      listed in `invalid_instructions`
- [ ] M3 build cost measured (shard size, wall time, max RSS)
- [ ] M4 full recompilation: 0 untranslated instructions
- [ ] M5 semantic tests pass (`cargo test --test semantics`, crates/recomp: hand-encoded guest
      code through the real analysis and emitter); add tests for any instruction the title stresses

## 2. Runtime R1–R5 (skeleton)
- [ ] R1 memory, heaps, loader (image, header, imports bound, data imports)
- [ ] R2 guest threads (PCR/TLS/KTHREAD, stacks, APCs)
- [ ] R3 sync (dispatcher, events, semaphores, mutants, timers, critical sections)
- [ ] R4 VFS (`game:`, `d:`, `cache:`, content mounts)
- [ ] R5 PM4 command processor + swapchain
- [ ] `<binary> --dump-imports`: every import bound; stubs listed in the notes

## 3. Integration
- [ ] I1 CRT init runs, `main` reached (threads created, files opened: list the boot file order)
- [ ] I2 Vd* sequence (VdInitializeEngines → ring buffer → write-back → video mode → EDRAM retrain)
- [ ] D3D found (`docs/plans/d3d-mirror.md` step 0): XDK/D3D version, function addresses named in
      `config/hooks.toml`, trace-only hooks and `RECOMP_D3D_TRACE` working
- [ ] I3 first XE_SWAP, steady frame rate (record fps, front buffer addresses, size)
- [ ] I4 frames presented through SDL3 + ash (often black until the draw path works)

## 4. Draw path and shaders
The default route is the **D3D mirror** (`docs/plans/d3d-mirror.md`): draws go through PM4 and
the renderer, but EDRAM emulation is not where the time goes. Surfaces, resolves, swaps and the
idle wait follow what the game's D3D means.
- [ ] xenos: the game's shader corpus (containers in the game files and `RECOMP_DUMP_SHADERS`
      captures) translates and passes naga + spirv-val
- [ ] Renderer: first logos/movies, menus, then 3D scenes render; `RECOMP_VK_VALIDATION=1` clean
- [ ] Write tracking (`gpu/watch.rs`, in the skeleton): check the renderer's frame line in a 3D scene
      (clean textures, faults); textures cost well under 1 ms a frame
- [ ] Mirror steps 2-5: surfaces as independent images, resolves kept on the GPU, swap untiled on
      the GPU, short idle (with the hazard check run on several routes); frames byte-identical to
      the PM4 route (behind a `RECOMP_D3D_MIRROR` switch you add with step 1)
- [ ] Performance: target frame rate in the heaviest scene (record draws/frame, GPU ms, CP ms, CPU
      waits); then the CP's own cost (index cache, redundant state, allocations)
- [ ] Mirror step 7 (tiling as one pass); skip step 6 (no gain on the first title)
- [ ] Draws without PM4 (mirror steps 8-10), each with a check mode at 0 differences
- [ ] One native route (step 11): delete the PM4 decoder, EDRAM emulation and the switches

## 5. Renderer correctness
- [ ] New formats and features the title uses (check the "Left" list in `docs/plans/gpu-renderer.md`)
- [ ] Post-processing chain matches reference footage (resolve dumps, compare against video)
- [ ] MSAA, predicated tiling, depth pre-pass/flicker checked in play
- [ ] EDRAM overlaps and transfers only if a pass really reads another surface's EDRAM leftovers
      (none did in the first title)

## 6. Input, audio, saves
- [ ] Pads (hot-plug, rumble), keyboard; autopress scripts for the main menu paths
- [ ] XAudio render driver, XMA contexts (0 decode errors, 0 underruns)
- [ ] Saves: create, write, reload on the next boot (record the package name, file, size)
- [ ] Profile settings, achievements unlock path

## 7. Overlay
- [ ] F1 / Back+Start panel, settings persisted, achievements from the XDBF, stats; frame rate
      unchanged with it shown

## 8. Bugs found while playing
- [ ] Play through the milestone's content; log each bug under "Bugs found while playing" in the
      notes (symptom, cause, fix, test, before/after)
