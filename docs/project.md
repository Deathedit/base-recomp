# Project

Filled in by `/start-recomp`. While any `TODO` is left, agents run `/start-recomp` before other work.

Date set up: TODO

## Game
- Title: TODO
- Runtime binary: TODO (recomp-init's pick from the title, or `recomp-init --set-binary NAME`; its log is NAME.log)
- Source: TODO (folder symlinked / folder copied / extracted from ISO with `iso-extract`)
- `game/default.xex` present: TODO

## recomp-init summary
- Title id: TODO
- XEX: TODO (format, encryption, compression)
- Base / entry: TODO
- Imports: TODO (xboxkrnl functions + variables, xam, other modules; stubs/missing in the runtime)
- Helpers found: TODO (savegprlr/restgprlr, savefpr/restfpr, savevmx/restvmx, setjmp/longjmp)
- Size: TODO (code bytes, `.pdata` functions, instructions)
- Notable: TODO (embedded sections, extra modules, C++ EH, shader containers ...)
- Static libraries: TODO (D3D9 version above all)

## Goals
- First milestone: TODO (first frame / menus / in-game / playable)
- Target platforms: TODO (Linux / Windows)
- Graphics route: D3D mirror (default, `docs/plans/d3d-mirror.md`); XDK for matching: TODO (yes, kept in
  `private/` / no, anchors)

## Git
- Commit name: TODO
- Commit email: TODO
- Pushing: TODO (default: never; the coordinator commits locally)

## Known facts
TODO (reference projects, known issues, engine/middleware, things to avoid)

## Work split
- Maximum parallel subagents: TODO
- Build job cap per agent: TODO (default `-j 8`)
- Reasoning: TODO (a few lines: why this split, main risk)

| stream | goal | owns (files/dirs) |
|---|---|---|
| coordinator | integration, merges, docs, ABI | `docs/`, `config/game.toml`, `crates/abi`, root `Cargo.toml`, merges |
| TODO | TODO | TODO |

## First steps (agreed)
TODO
