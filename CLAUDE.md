# Agent rules

An all-Rust static recompilation skeleton for Xbox 360 games: XEX loader, PowerPC → Rust
recompiler (`xrecomp`), native runtime (kernel/XAM, threads, Vulkan GPU, XMA audio, SDL3 input,
saves, overlay). The game is in `game/` (never committed). The runtime binary is named per project
(`[title] runtime_binary` in `config/game.toml`, set by `recomp-init`; `xrun` in the unnamed
skeleton), and so is its log (`<binary>.log`). Commands below write `<binary>` for it.

## First
- If `docs/project.md` is missing or still has `TODO` fields, run `/start-recomp` before any other
  work.
- Read `docs/project.md` (game, milestone, commit identity, work split), `docs/roadmap.md`, the
  end of `docs/notes.md`, and the plan in `docs/plans/` for the area you'll touch.
  `docs/pitfalls.md` lists known traps; `docs/workflow.md` covers how to run, test and debug.

## Hard rules
- **All Rust.** Never use XenonRecomp, XenosRecomp, plume or any other C++ toolkit, and never
  link to or run them. You may read them as reference and port their logic.
- **Cargo only through nix-shell**, always with a job cap:
  `nix-shell --run 'cargo build --release -j 8 --bin <binary>'`. There's no compiler outside the shell.
  Use `-j` 8 or less unless `docs/project.md` says otherwise. Two parallel agents means two builds.
- **Never commit** `game/`, `private/`, `user/`, `build/` or anything under `generated/` except
  `generated/guest-stub/`. No game data, keys or dumps go in the repository.
- **Git identity** comes from `docs/project.md` (`git -c user.name=... -c user.email=... commit`).
  **Never push** unless `docs/project.md` or the user says so.
  Never push to base-recomp: a project cloned from it must have its own fresh `.git`
  (`/start-recomp` step 0 checks this).
- **The ABI contract** (`docs/plans/abi.md`) is frozen. Only the coordinator changes it. Helper
  functions may be added in `crates/abi`.
- **Parallelism:** at most the number of subagents `docs/project.md` allows, each in its own
  stream with the file ownership listed there. Don't edit files another stream owns. Ask the
  coordinator instead.

## Working
- Adding recompiler hooks (`config/hooks.toml`) and regenerating `generated/` is fine whenever it
  makes testing faster.
- **Graphics: the D3D mirror is the default route** (`docs/plans/d3d-mirror.md`). Hook the game's
  D3D and act on what it means (surfaces, resolves, swap, idle) instead of emulating EDRAM and the
  GPU's timing from PM4. PM4 is the bring-up path and the reference: while the mirror is being
  built, keep a switch and a check mode that compares the two routes; once the mirror covers
  everything, delete PM4 and EDRAM emulation for one native route (keep a commit with both). The
  mirror isn't in the skeleton yet: `d3d/` and its switches are yours to write.
  Only use the XDK for names, addresses and structure offsets; never copy its code or headers.
- In a worktree whose `generated/` entries are symlinks to main's, **delete those symlinks before
  regenerating**, or `xrecomp` writes into main's copy.
- Verify with real runs (`--headless --seconds N --log-dir build/<run>`), frame dumps
  (`RECOMP_DUMP_FRAMES`) and logs, not only unit tests. Look at the frames.
- Record every finding in `docs/notes.md`: guest addresses, register values, sizes, frame numbers,
  fps, before/after numbers. A note without numbers is not a finding. Bugs seen in play go under
  "Bugs found while playing" (symptom, cause, fix, test).
- Fix root causes in the runtime. A title-specific workaround goes in the runtime's game-fixes
  module, can be turned off with `RECOMP_NO_GAME_FIXES=1`, and is written up in the notes.
  Don't throttle globally to hide a race.
- Tests that need the game read `RECOMP_XEX` (path to a real `default.xex`) and skip when it's unset.
- Keep `docs/roadmap.md` and the plan docs up to date when a milestone lands or a design changes.
