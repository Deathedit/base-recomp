# recomp-tools

## recomp-init

Sets up a new game. Run it first, from the repository root:

```sh
nix-shell --run 'cargo run --release -j 8 --bin recomp-init -- game/'          # a game folder
nix-shell --run 'cargo run --release -j 8 --bin recomp-init -- disc.iso'       # extracts to game/ (asks first)
```

- An ISO (XGD2, XGD3 or plain XDVDFS) is listed, then extracted to `game/`
  (`--extract-to DIR`) after a `[y/N]` confirmation; `--yes` skips the question.
- Finds `default.xex` (a path to a `.xex` works too) and prints the title id, the title
  name (XDBF), version, compression, encryption, base, entry, image size, static
  libraries, import libraries with counts and the `.pdata` count.
- Runs the analysis (well under a second) for the save/restore helpers and
  setjmp/longjmp, and writes `config/game.toml` (`--config PATH`) with `# TODO` lines
  for anything not found. It overwrites the committed template freely; any other
  existing config needs `--force` (the old one is kept as `game.toml.bak`).
- Prints a size summary (code bytes, functions, instructions, jump tables, imports,
  a size class) and the next commands.
- `--dry-run` writes nothing; `--template` prints the empty template.

## xdump

`xdump <default.xex> [--image out.bin] [--imports]`: every XEX header field, pages,
sections, imports, TLS, an FNV-1a hash of the image, and optionally the image itself.
