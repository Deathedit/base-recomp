# base-recomp

A reusable skeleton for **static recompilation of Xbox 360 games, written entirely in Rust**.
It turns a game's `default.xex` into Rust (one function per guest function) and links it with a
native runtime that replaces the console's kernel, XAM, GPU and audio hardware.

It comes from a finished recompilation of one title, which boots, renders, plays audio, takes
input, saves and loads, with the game-specific parts removed. What's already there:

- **XEX2 loader** (decryption, decompression, imports named by Xenia's ordinal tables, XDBF resources)
- **PowerPC decoder, analysis and recompiler**: functions from `.pdata` and call/gap discovery,
  jump tables, save/restore helpers, setjmp/longjmp, sharded output crates
- **Runtime**: 4 GiB guest address space, heaps, guest threads, the kernel dispatcher, VFS, XAM
  (profile, content packages as folders, saves), ~190 kernel and XAM imports
- **GPU**: a PM4 command processor and a Vulkan renderer (ash). Xenos microcode is translated to
  WGSL, then to SPIR-V through naga. It handles EDRAM render targets, resolves, MSAA and textures.
- **Audio**: XAudio render driver, XMA decoder (a Rust port of FFmpeg's), SDL3 output
- **Input**: SDL3 gamepads (hot-plug, rumble), keyboard, scripted input for test runs
- **Overlay**: stats, settings and achievements (read from the XEX's XDBF)

Each game still needs its own work: unknown imports, game-specific bugs, and renderer features the
earlier title never used. The docs here are written so a Claude Code agent can do most of that work.

## Requirements
- Linux with **Nix** (the build runs in `nix-shell`; the shell provides clang, lld, SDL3, Vulkan).
  Windows is a target of the runtime but not of this build setup yet.
- A **Vulkan 1.3 GPU**. The renderer prefers `VK_EXT_external_memory_host` and falls back without it.
- **Your own, legally obtained copy of the game.** No game data is included or ever committed.

## Quick start
```sh
# 0. Copy the skeleton into a folder named for your project, and cut it loose from base-recomp's
#    history, so nothing is ever pushed back to base-recomp
git clone https://github.com/Deathedit/base-recomp my-game-recomp
cd my-game-recomp
rm -rf .git
git init -b main && git add -A && git commit -m "Start from base-recomp"

# 1. Put the game in game/: a folder with default.xex, or an ISO
cp -r /path/to/game_folder game/                   # or: ln -s /path/to/game_folder game
nix-shell --run 'cargo run --release -j 8 --bin iso-extract -- my.iso game/'   # for an ISO

# 2. In Claude Code, interview + project setup (writes docs/project.md)
/start-recomp

# 3. By hand, the same steps:
nix-shell --run 'cargo run --release -j 8 --bin recomp-init -- game/'      # writes config/game.toml, names the binary
nix-shell --run 'cargo run --release -j 8 --bin xrecomp -- config/game.toml' # writes generated/
nix-shell --run 'cargo build --release -j 8 --bin <binary>'   # the name recomp-init printed
nix-shell --run 'target/release/<binary> game'      # add --headless --seconds 60 --log-dir build/run
```
The first goal for a new title is the first presented frame. `docs/roadmap.md` lists the milestones.

## Layout
| path | what |
|---|---|
| `crates/abi` | the contract between generated code and the runtime: context, memory, function table |
| `crates/xex` | XEX2 loader, imports, XDBF |
| `crates/ppc`, `crates/analyse`, `crates/recomp` | decoder (`xdis`), analysis, recompiler (`xrecomp`) |
| `crates/xenos` | Xenos shader microcode → WGSL → SPIR-V |
| `crates/xma` | XMA decoder (LGPL) |
| `crates/runtime` | the runtime binary (named per game by `recomp-init`, `xrun` until then): kernel, XAM, GPU, audio, input, overlay |
| `crates/tools` | `xdump`, `recomp-init` |
| `crates/iso` | `iso-extract` (XDVDFS, pure Rust) |
| `config/` | `game.toml` (per title), `hooks.toml`, `switch_tables.toml` |
| `generated/` | the recompiler's output (ignored by git, except `guest-stub`) |
| `scripts/autopress/` | scripted input for test runs (add per-game scripts here; syntax in its README) |
| `docs/` | project file, roadmap, notes, plans, workflow, pitfalls, resources |
| `game/`, `user/`, `build/`, `private/` | game files, saves/settings, run output, your scratch (all ignored) |

## Licence
MIT, except:
- `crates/xma` is **LGPL-2.1-or-later** (ported from FFmpeg; see its `NOTICE`);
- the Xbox 360 export ordinal tables in `crates/xex` come from Xenia and are **BSD**-licensed.

Xbox 360 is a trademark of Microsoft. This project isn't affiliated with Microsoft or any publisher.

A fresh checkout builds against `generated/guest-stub`, so `recomp-init` and `iso-extract` work
before any recompiling; `xrecomp` switches the runtime to the real guest code (`xrecomp --link-stub`
switches back; see `crates/recomp/README.md`). The runtime refuses to run on the stub.
