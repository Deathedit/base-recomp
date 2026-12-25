# Scripted input for test runs

Per-game scripts go here (`<name>.txt`, one per flow worth repeating: reach the main menu, a race or
level, a save). `--autopress` with `RECOMP_AUTOPRESS_SEQ=@scripts/autopress/<name>.txt` (or an inline
list) presses one step every 90 presented frames (3 s at 30 frames/s), from frame 150; the last step
repeats. A step is held for 8 frames, or for the whole period with `!`.

Syntax: steps separated by spaces, commas or new lines, `#` comments. A step is buttons joined by
`+`: `S`/`START`, `BACK`, `A`, `B`, `X`, `Y`, `U`, `D`, `L`, `R`, `LB`, `RB`, `LT`, `RT` (triggers fully
pressed), `-` (nothing). Suffixes: `!` (whole period), `*N` (N times). `RECOMP_AUTOPRESS_PERIOD` changes
the period, `RECOMP_AUTOPRESS_UNTIL` stops at a frame.

Frame counts depend on load times: start from a fresh `--user` dir per run (so saves don't leak
between runs) and check with `RECOMP_DUMP_FRAMES=dir:150`.

```
nix-shell --run 'RECOMP_AUTOPRESS_SEQ=@scripts/autopress/main_menu.txt \
  target/release/<binary> game --headless --seconds 120 --log-dir build/run --user build/u1 --autopress'
```

Record each script in a table here: name, what it reaches, the frames of the key screens.
