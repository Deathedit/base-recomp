# recomp-runtime (`xrun`)

The host side of a recompiled game: kernel and XAM imports, threads and sync, the file
system (`game/` read-only, `user/` for saves and cache), the Xenos GPU front end and a
Vulkan (ash) renderer, XAudio + XMA audio over SDL3, input, and the F1 overlay.

```sh
target/release/xrun [GAME_DIR] [--headless] [--seconds N] [--log-dir DIR] [--user DIR] \
    [--config FILE] [--symbols FILE] [--trace-imports] [--break-import NAME] \
    [--dump-imports] [--autopress] [--record FILE] [--replay FILE] [--quiet]
```

Logs: `xrun.log` (everything) and `files.log` in `--log-dir`.

## Per-game settings

`config/game.toml` (`--config`, else `RECOMP_CONFIG`, else `config/game.toml` in the
current directory; missing = defaults), read by `src/config.rs`:

- `[title]`: `name` (window title, overlay header; empty = the XEX's XDBF title),
  `title_id`, `xex` (file in the game folder, default `default.xex`), `runtime_binary`
  (informational, default `xrun`), `target_fps` (overlay stats, default 30);
- `[video]`: `width`, `height`, the display mode reported to the game and the default
  window size (default 1280x720; `RECOMP_VIDEO_MODE=WxH` overrides it,
  `RECOMP_WINDOW_SIZE=WxH` sets only the window).

Game-specific fixes go in `src/game/mod.rs` (empty in the skeleton; its doc comment
explains slot swaps and recompiler hooks). `RECOMP_NO_GAME_FIXES=1` disables them.

The guest code comes from the `guest` workspace dependency: `generated/guest-stub` until
`xrecomp` has run, then `generated/guest-index` (see `crates/recomp/README.md`).
