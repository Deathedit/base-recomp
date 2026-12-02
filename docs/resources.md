# Resources

Public references. The C++ projects are for **reading only**: port their logic to Rust, and never
link to or run them (see `CLAUDE.md`). Respect each project's licence when porting. Credit the
source in a comment, and keep LGPL code in its own crate as `crates/xma` does.

## Recompilation projects
- **XenonRecomp**: https://github.com/hedge-dev/XenonRecomp
  The C++ PowerPC → C++ recompiler. Reference for instruction semantics, helper detection
  (save/restore, setjmp), jump-table patterns and VMX128 decoding.
- **XenosRecomp**: https://github.com/hedge-dev/XenosRecomp
  The C++ Xenos shader → HLSL translator. `shader_code.h` (microcode bitfields),
  `shader_recompiler.cpp` (fetch/ALU/control-flow semantics) and `shader.h` (D3D container format)
  are the references for `crates/xenos`.
- **UnleashedRecomp**: https://github.com/hedge-dev/UnleashedRecomp
  A complete recompiled game built on the two above. Its runtime (kernel/XAM imports, GPU, audio,
  saves) is a working example of what a title needs.

## Emulators
- **Xenia**: https://github.com/xenia-project/xenia
  The main reference for the console's behaviour: kernel imports (`src/xenia/kernel/xboxkrnl/`),
  XAM (`src/xenia/kernel/xam/`), GPU registers, EDRAM, formats, resolves and tiling
  (`src/xenia/gpu/`), XMA (`src/xenia/apu/`), and the export ordinal tables this repo uses (BSD).
- **xenia-canary**: https://github.com/xenia-canary/xenia-canary
  The actively maintained fork. Newer fixes for XAM (content, profiles, achievements, XMsg) and the
  GPU. Check here first when Xenia's behaviour looks outdated.

## Hardware and formats
- **Free60 wiki**: https://free60.org
  Community documentation of Xbox 360 hardware and file formats (XEX, STFS, disc layout). Useful
  background, though some pages are incomplete. Xenia's sources are the authority when they disagree.
- **FFmpeg**: https://github.com/FFmpeg/FFmpeg
  `libavcodec/wmaprodec.c` has the WMA Pro / XMA decoder that `crates/xma` was ported from (LGPL).
- **PowerPC references**: IBM's *PowerPC Microprocessor Family: The Programming Environments Manual
  for 64-bit Microprocessors* (the base ISA, branch/CR/XER/FPSCR semantics) and the *AltiVec
  Technology Programming Environments Manual* (VMX; the 360's VMX128 extends it). Both are freely
  available as PDFs; search by title. The VMX128 extensions are documented only in the projects above.

## Graphics
- **Vulkan specification**: https://registry.khronos.org/vulkan/
  The spec, extension specs (e.g. `VK_EXT_external_memory_host`), and the validation layer's
  message meanings.
- **Vulkan documentation**: https://docs.vulkan.org
  Guides and samples, easier to read than the spec for synchronisation and MSAA.
- **SPIR-V specification**: https://registry.khronos.org/SPIR-V/
  For the hand-assembled geometry shader and the post-passes on naga's output.
- **WGSL specification**: https://www.w3.org/TR/WGSL/
  The language xenos emits.
- **ash**: https://github.com/ash-rs/ash (API docs: https://docs.rs/ash)
  The Rust Vulkan bindings the renderer and the window use.
- **naga**: https://github.com/gfx-rs/wgpu (the `naga/` directory; API docs: https://docs.rs/naga)
  WGSL front end, validator and SPIR-V back end. The version is pinned in `Cargo.toml`.

## Platform
- **SDL3**: https://wiki.libsdl.org/SDL3
  Window, gamepad (mappings, rumble, hot-plug), keyboard and audio stream APIs.
- **sdl3 crate**: https://docs.rs/sdl3
  The Rust bindings the runtime uses.
