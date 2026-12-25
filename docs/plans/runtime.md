# The runtime: `crates/runtime`, binary `<binary>` (`[title] runtime_binary`; `xrun` until recomp-init names it)

The host program that replaces the 360's kernel, XAM and GPU. It loads `default.xex`, fills the
function table from `guest::FUNCTIONS` and the import thunks, and runs `guest::ENTRY_POINT` on a
guest thread. The only things it uses from the guest crate are `ENTRY_POINT` and `FUNCTIONS` (see
`abi.md`).

```
nix-shell --run 'cargo run --release -j 8 --bin <binary> -- game'   # window
<binary> GAME [--headless] [--seconds N] [--trace-imports] [--break-import NAME]...
          [--dump-imports] [--log-dir DIR] [--user DIR] [--symbols symbols.tsv] [--quiet]
          [--autopress] [--record FILE] [--replay FILE]
```

## Layout

| module | what |
|---|---|
| `platform/{linux,windows}.rs` | 4 GiB guest reservation (+ the function table), protection, the physical alias, fault handler, futex / WaitOnAddress |
| `memory.rs` | the address space: RW below 0xA0000000; one 512 MiB memfd mapped at 0xA0000000, 0xC0000000, 0xE0000000; first 64 KiB PROT_NONE; GPU MMIO 0x7FC80000 is plain memory |
| `heap.rs` | first-fit heaps: user 0x00100000–0x40000000, virtual 0x40000000–0x7F000000, physical 0xA0000000–0xC0000000 |
| `loader.rs` | image copy, XEX header copy, module struct, import binding, data imports, KeTimeStampBundle |
| `imports.rs` | the registry (`exports!`), 512 trampolines for stubs, traced and broken imports |
| `kernel/dispatch.rs` | dispatcher: one lock, per-thread condvars, wait-any/all, timeouts, alerts |
| `kernel/objects.rs` | handles (0xF8000004 +4), guest dispatcher headers mapped by address (a stamp at +0xC) |
| `kernel/thread.rs` | guest threads: PCR / TLS / KTHREAD (TEB) blocks, 64 MiB host stacks, APCs, affinity, suspend/resume, ExTerminateThread by unwinding |
| `kernel/{sync,timer,memory,rtl,misc,file}.rs` | the xboxkrnl imports |
| `vfs.rs` | `game:`, `d:`, `\Device\Cdrom0` → the game folder (case-insensitive index); `cache:`, `\Device\Harddisk0\Partition1` → the user folder; symbolic links; content mounts |
| `xam.rs`, `input.rs` | XAM: one profile, content packages as folders, notifications, XMsg (achievements), the pad |
| `apu/` | XAudio render driver, SDL3 output, XMA hardware (`apu/xma.rs`, decoder in `crates/xma`) |
| `gpu/` | PM4 command processor, Vd* imports, tiling, the Vulkan renderer, the window (see `gpu.md`, `gpu-renderer.md`) |
| `overlay/` | stats, settings, achievements (see `overlay.md`) |
| `game/` | title-specific fixes, off with `RECOMP_NO_GAME_FIXES=1` (empty in the skeleton) |
| `debug.rs`, `log.rs` | symbols, back chains, unmapped calls, faults, watches/peeks/sampler; `<binary>.log` / `files.log` |

## Guest threads
- r13 = PCR (0xAB0 bytes): +0 TLS pointer, +0x70 stack top, +0x74 stack limit, +0x100 KTHREAD,
  +0x10C processor number (= the thread's affinity). TLS: 0x100 bytes. When the XEX has no raw TLS
  data, its slot +0x10 is 0xFFFFFFFF. KTHREAD/TEB: +0x14C thread id; its address is the thread's
  dispatcher object.
- r1 = stack top - 0x80, back chain 0. MXCSR DAZ|FTZ on every guest thread.
- Interrupts (vblank, the CP's INTERRUPT) and the audio callback run on host threads with their own
  guest context (`spawn_host_guest`). They write their cpu number to PCR+0x10C first.

## Time
- Timebase 49.875 MHz (`KeQueryPerformanceFrequency`). The recompiler's `mftb` counts at this rate.
- A host thread refreshes KeTimeStampBundle every millisecond.

## GPU front end
- `VdInitializeRingBuffer(phys, log2)`: a ring of 2^(log2+3) bytes. The CP thread polls
  CP_RB_WPTR (MMIO 0x1C5, which D3D writes) and writes RPTR (register and write-back).
- Packets: type 0/1/2; type 3 INDIRECT_BUFFER(_PFD), WAIT_REG_MEM, REG_RMW, REG_TO_MEM, MEM_WRITE,
  COND_WRITE, EVENT_WRITE(_SHD/_EXT/_ZPD), INTERRUPT, XE_SWAP, DRAW_INDX(_2), SET_CONSTANT(2),
  LOAD_ALU_CONSTANT, SET_SHADER_CONSTANTS, IM_LOAD(_IMMEDIATE), bin masks/selects (predication).
- VdSwap writes the front buffer's texture fetch constant, then `XE_SWAP 'SWAP' front width height`,
  padded to 64 dwords. XE_SWAP untiles the front buffer and hands it to the window. Each frame,
  the log gets a line with the size, the address and the draw/resolve counts.
- Without the renderer (`RECOMP_NO_RENDERER`, tests, no Vulkan): draws are counted and skipped,
  and resolves fill their destination with RB_COLOR_CLEAR.

## Saves, profile, content
- Content packages are folders: `<user>/content/<type:08X>/<file name>/`, with `<file name>.name`
  (display name) and `.thumb` beside them. A package is mounted as `<root>:` until XamContentClose.
- Free space is reported below 4 GiB (see `docs/pitfalls.md`).
- XamUserReadProfileSettings: stored values from `<user>/profile/<id>.bin`, otherwise a fresh
  profile's dashboard defaults. Title-specific settings get no value.

## Input
- SDL3 gamepads on an `input` thread (works headless): hot-plug, the first four pads take ports
  0–3, XInput deadzones, rumble via XamInputSetState. Port 0 merges the first pad and the window
  keyboard.
- Window keys: arrows d-pad; Enter Start; Backspace Back; Space/Z A; X/Esc B; C X; V Y; Q/E
  shoulders; WASD left stick; IJKL right stick; LShift right trigger; LCtrl left trigger.

## Not implemented
- SEH / C++ exceptions: RtlRaiseException logs and stops the run. If a title really throws
  (RtlUnwind, `__CxxThrowException`, `__C_specific_handler` reached), this needs a design: hooks on the
  CRT's throw, or unwinding driven by `.pdata`.
- Networking: Winsock/XNet past WSAStartup are stubs (no network).

## Guesses to verify per title
The first real calls show if these are right. The runtime logs r3–r10 of each Vd* import once
(`[vd]` lines):
VdSwap (pointer vs value width/height), VdGetSystemCommandBuffer, VdInitializeScalerCommandBuffer,
XamUserGetXUID (with or without the type argument), XamShowDeviceSelectorUI. These were right for an
XDK 2.0 title. Check them again for other XDK versions (xdump lists the static libraries' versions).
