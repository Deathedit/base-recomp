---
description: Set up a new recompilation project. Gets the game into game/, runs recomp-init, interviews the user, agrees on a work split, writes docs/project.md
argument-hint: "[path to a game folder or .iso]"
---

# /start-recomp

You are setting up this skeleton for a new Xbox 360 title. Interview the user a few questions at a
time. Use the AskUserQuestion tool when it's available (2–4 questions per call, with sensible
options); otherwise ask in plain text and wait for the answers. Don't write code in this command.
The only files you write are `docs/project.md`, and `game/` when the user agrees.

First read `CLAUDE.md`, `docs/project.md` (the template), `docs/roadmap.md` and `docs/workflow.md`.
If `docs/project.md` is already filled in, show the user a summary and ask whether to start over or
only update some fields.

Argument (optional): `$ARGUMENTS`, a game folder or an ISO path. If it's given, skip the question
in step 1.

## 0. Own repository
This project must not push to base-recomp. Check git first:
- If there is no `.git`, offer `git init -b main` plus a first commit ("Start from base-recomp").
- If `.git` is still base-recomp's (a remote URL containing `base-recomp`, or the root commit is
  base-recomp's, `e66fa090673a148a8d68fe183693dcc0dee81d6c`, check with `git rev-list --max-parents=0 HEAD`), explain that the folder
  still carries base-recomp's history and remote. Offer to detach it: `rm -rf .git`, then
  `git init -b main`, `git add -A` and a first commit. **Ask before deleting `.git`**, and show
  `git status` first if there are uncommitted changes.
- Otherwise (already its own repository), carry on.

## 1. Game source
Ask: is the game a **folder** (already extracted, with `default.xex`) or an **ISO**? Get the path.

**Folder**
- Check that `<path>/default.xex` exists (any case). If it doesn't, look one level down for it,
  since dumps often nest the files. If it still isn't there, say so and stop.
- If `game/` already exists and isn't empty, ask before replacing it.
- Offer two choices: **symlink** (`ln -s <path> game`; no copy, but the source must stay where it is)
  or **copy** (`cp -r <path>/. game/`; uses disk space, but game/ is self-contained). Do what they pick.

**ISO**
- Explain: Xbox 360 discs use the XDVDFS file system, with the game partition at an offset. The
  `iso-extract` tool (pure Rust, in this repo) copies every file out. The extracted size is about
  the size of the ISO's game data, often 4–8 GiB.
- Offer to run it, and **wait for a yes** before running:
  `nix-shell --run 'cargo run --release -j 8 --bin iso-extract -- <iso> game/'`
- Then check `game/default.xex`. Report the file count and size (`du -sh game`).

The user must own the game. Don't help obtain copies.

## 2. recomp-init
Run `nix-shell --run 'cargo run --release -j 8 --bin recomp-init -- game/'` and show the user a
short summary of its output:
- title id, XEX format (XEX2, encryption, compression), base address, entry point;
- import counts (xboxkrnl / xam / other modules; functions vs variables). Check how many of those
  imports the runtime implements; `<binary> --dump-imports` lists them after the first build;
- the save/restore helpers and setjmp/longjmp it found (or the ones missing);
- the size summary: code bytes, `.pdata` functions, instruction count, embedded sections;
- the static libraries and their versions, above all D3D9's (the D3D mirror's hook list and
  structure offsets depend on it; see `docs/plans/d3d-mirror.md`).

It writes `config/game.toml` and names the runtime binary after the title's initials ("Some Racing
Game" → `srg`): `runtime_binary` in the config, the Cargo binary in `crates/runtime/Cargo.toml`, and
the log it writes (`srg.log`). If it fails or a helper is missing, note it as the first task. Don't
fix it now.

## 3. Questions
Ask in two or three rounds:
1. **Game title** (for the docs and window title) and the **runtime binary name**: show the one
   recomp-init picked. Another name: `recomp-init --set-binary NAME` (lowercase letters, digits,
   `-` or `_`), which rewrites the config and the Cargo binary, and the log follows.
2. **First milestone**: boot to the first presented frame / menus / in-game / playable start to
   finish. Recommend "first frame" for a new title.
3. **Target platforms**: Linux, Windows, or both. The runtime has platform code for both, but this
   build setup only covers Linux.
4. **Commit identity**: the name and email to commit with, and whether pushing is **ever** allowed
   (default: never; the coordinator commits locally).
5. **What they already know**: reference projects (other recomps of this or similar titles, Xenia
   compatibility reports), known issues, engine/middleware (e.g. Havok, Bink, a known engine),
   anything to avoid.
6. **The XDK** matching the title's D3D version: do they have it locally? Graphics take the D3D
   mirror route by default (`docs/plans/d3d-mirror.md`), and matching the XDK's D3D library is the
   fast way to name the functions to hook. It stays under `private/` (never committed), and only
   names, addresses and structure offsets are used. Without it, D3D is found from anchors (the Vd*
   import callers, the packets functions write), which takes longer.

## 4. Work split (recommend, then the user decides)
Make a recommendation from recomp-init's numbers and the skeleton's state (see `docs/roadmap.md`:
the recompiler, runtime, renderer, audio, input, saves and overlay already exist and worked for one
title). Consider:
- **Code size / functions**: for reference, the first title had 1.4M instructions in 16k functions.
  That gave 47 shards of 30k instructions, and a full release guest build took 38 s at `-j 10` on 16
  threads, with up to 0.7 GiB per rustc. Scale from there. Bigger titles mean slower iterations,
  and two parallel builds double the memory use (check `nproc` and `free -g`).
- **Imports**: count how many `--dump-imports` reports as stubs or missing. Many missing XAM/kernel
  imports point to a runtime stream.
- **XEX features**: LZX compression, missing helpers, missing `.pdata`, many jump tables, C++
  exceptions (RtlUnwind/`__CxxThrowException`), multiple modules (extra `.xex`/`.xexp` files),
  the number of shader containers in the game files.
- **Milestone**: for "first frame", almost all the work is serial (recompile → fix → boot → fix).

Typical options to offer:
- **1 integrator** (the coordinator alone or with one subagent): best until the first frame,
  because every blocker is on one path.
- **2 streams**: A = recompiler and boot (xrecomp, analysis, hooks, CRT init → main),
  B = runtime/kernel/XAM (missing imports, threads, files); later B becomes GPU.
- **4 streams** (after the first frame): recompiler bring-up / runtime and kernel / GPU
  (renderer + xenos) / audio, input and saves.

Explain the recommendation in a few lines with the main risk. Parallel streams before the game boots
mostly wait on each other. Merge conflicts in `crates/runtime` are the usual cost, and each extra
build costs RAM. Then let the user pick **the maximum number of parallel subagents** and the streams.
For each stream, write down the files and directories it owns. Use `docs/workflow.md`'s ownership
table as a starting point.

## 5. Write docs/project.md
Fill every field of the template: game, source, recomp-init summary, milestone, platforms, commit
identity and push rule, known facts, subagent limit, the streams with ownership, and today's date.
Remove the `TODO` markers. Show the user the written file briefly.

Write the graphics route in `docs/project.md` too: the D3D mirror (default), with whether the XDK
is available for matching.

Then propose the first concrete steps for the chosen milestone, for example:
1. `xrecomp config/game.toml`: aim for 0 untranslated instructions, 0 unresolved jump tables, and
   record the counts in `docs/notes.md`;
2. `cargo build --release -j 8 --bin <binary>`;
3. `<binary> game --headless --seconds 30 --log-dir build/run1`: read `<binary>.log` for unimplemented imports,
   unmapped calls and faults, and record how far it gets;
4. the first fixes, by stream.

**Wait for the user's go-ahead** before starting any of it.
