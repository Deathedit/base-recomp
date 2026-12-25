# xrecomp

The recompiler: Xenon PowerPC (`default.xex`) to Rust shard crates in `generated/`.

```sh
nix-shell --run 'cargo run --release -j 8 --bin xrecomp -- config/game.toml'
```

Options: `--xex PATH`, `--out DIR`, `--analyse-only` (report only, no crates, no relink),
`--trivial` (compile-time spike), `--link-stub` (see below).

The repository root is the config file's grandparent (`<root>/config/game.toml`).

## What it writes

- `generated/guest-00` ... `guest-NN`: address-contiguous shards of about `shard_insns`
  instructions; `generated/guest-big`: functions over `big_function_insns`;
- `generated/guest-index`: `ENTRY_POINT`, `FUNCTIONS` (the function table) and
  `IS_STUB = false`;
- `generated/report.txt`, `symbols.tsv`, `shards.txt`; `config/switch_tables.toml`;
- in the root `Cargo.toml`: the guest profile block and the guest link (below).

Only files whose bytes changed are rewritten, so an unchanged shard isn't rebuilt.

## The guest link: building with no game

The runtime (`crates/runtime`) depends on the workspace dependency `guest`, defined in
the root `Cargo.toml` between two markers:

```toml
# BEGIN xrecomp guest link (rewritten by xrecomp; see crates/recomp/README.md)
guest = { package = "guest-stub", path = "generated/guest-stub" }
# END xrecomp guest link
```

- **Fresh skeleton:** `guest` is `generated/guest-stub`, a small hand-written crate that
  is committed (the only thing in `generated/` that is). It has the same API as the
  real index (`ENTRY_POINT`, `FUNCTIONS`, `IS_STUB = true`), so the whole workspace
  builds and tests with no game present, and `recomp-init` / `iso-extract` run on a
  fresh checkout.
- **After `xrecomp`:** it rewrites that line to
  `guest = { package = "guest-index", path = "generated/guest-index" }` and fills the
  profile block (`# BEGIN xrecomp guest profiles`), so the next `cargo build --bin <binary>`
  links the game's code.
- **Back to the stub:** `xrecomp --link-stub` restores the stub line and empties the
  profile block (no analysis). Use it before deleting `generated/`, or to build the
  runtime without the game.

The runtime refuses to start a game while it's linked to the stub (`IS_STUB`), with a message
saying to run xrecomp; `RECOMP_ALLOW_STUB=1` overrides that (runtime experiments).

Why this mechanism: `generated/` stays entirely git-ignored apart from the stub (no
tracked file is overwritten with megabytes of generated code), and the switch is one
line in a file xrecomp already maintains. The catch: if the link points at
`generated/guest-index` and `generated/` is deleted, Cargo can't load the workspace at
all. Recover with `target/release/xrecomp config/game.toml --link-stub` (the binary
still exists), `git checkout Cargo.toml`, or by editing the line back to the stub.

## Config

`config/game.toml` (read by `analyse::Config`): `xex`, `out`, `shard_insns`,
`big_function_insns`, `dev_opt_level`, `release_opt_level`, `big_opt_level`,
`codegen_units`, `invalid_instructions`, `functions`, `switch_overrides`, `[helpers]`,
`[setjmp]`; `[title]` and `[video]` are accepted and ignored here. `config/hooks.toml`:
`hooks = [...]`, the functions the runtime overrides (emitted as `orig_sub_X`).
`RECOMP_DEBUG_BCTR=addr` traces jump-table detection for one `bctr`.
