# Findings: <game title>

The project log. Newest findings go at the end of their section. Each entry gets a date, guest
addresses (`sub_8XXXXXXX`, globals), sizes, frame numbers, fps and before/after numbers. Write
down what you measured, not what you assume. Generic lessons that would help another title also
go in `docs/pitfalls.md`.

Suggested sections, added as the work reaches them:

- `## default.xex` (xdump/recomp-init: title id, format, base/entry, pages, sections, .pdata,
  TLS, static libraries and XDK version, imports)
- `## Recompiler` (decoder histogram, analysis counts, helpers, setjmp sites, jump tables, data
  in code, untranslated instructions, build cost, semantic tests)
- `## Runtime` (imports bound and stubbed, guesses to check, threads, files)
- `## Integration` (I1–I4: threads at boot, boot file order, the Vd* sequence, the first swap)
- `## Shaders` (corpus results, opcodes used, gaps)
- `## Renderer` (what renders, draws/resolves per frame, formats, performance, validation)
- `## Input / Audio / Saves` (pads, autopress paths, XAudio callback, XMA, save flow, package
  names, profile settings)
- `## Overlay` (achievements from the XDBF, unlock path, cost)
- `## Check on main after <merge>` (one entry per merge: tests passed, run length, fps, frames
  checked)
- `## Bugs found while playing`

## default.xex

## Recompiler

## Runtime

## Integration

## Bugs found while playing
<!-- One ### per bug: symptom (with frame numbers / script), evidence, cause (addresses), fix,
     test, before/after numbers. -->
