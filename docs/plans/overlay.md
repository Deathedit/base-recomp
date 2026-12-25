# The runtime overlay

An in-game overlay drawn by the runtime over the game image: a stats panel, a right-side panel with
Settings and Achievements tabs, and achievement toasts. **F1** toggles the panel; on a pad,
**Back+Start held 0.5 s**. While the panel is open the game gets neutral pads
(`overlay::filter_pad`), and the keys go to the panel. The header shows the runtime name and version;
the footer shows the renderer device's Vulkan version.

Code: `crates/runtime/src/overlay/`, the XDBF parser in `crates/xex/src/xdbf.rs`, and small marked
hooks elsewhere (`// overlay hook`).

## Modules
| file | what |
|---|---|
| `mod.rs` | global state (one mutex), `RECOMP_OVERLAY` / `RECOMP_OVERLAY_SIZE` / `RECOMP_UNLOCK_ACHIEVEMENT`, per-frame build, input (keys, mouse, pad), the pad filter, dump compositing, the per-frame cost log |
| `layout.rs` | the scale rule and anchors; unit tests at 3440x1440, 2560x1440, 1920x1080, 1280x800, 4K, 720p |
| `draw.rs` | `DrawList` of axis-aligned quads (pixel rect, atlas UV rect, premultiplied colour per side), clip stack, the RGBA8 1024² atlas (shelf packer, dirty rows, emptied when full or on a scale change) |
| `paint.rs` | primitives: fill, rounded fill, 1 px borders, rounded borders, horizontal ramp, text, icons, images |
| `text.rs` | embedded fonts (ab_glyph), glyph cache at the final pixel size, kerning, baselines, ellipsis, word wrap (kerning and wrap cached per thread) |
| `icons.rs` | line icons (gauge, close, sliders, trophy, lock, chevron) as polylines, rasterised by distance to the stroke |
| `ui.rs` | the components: stats (compact / expanded), right panel (header, tabs, Settings, Achievements, footer hints, scrollbar), scrim, toast with its motion |
| `stats.rs` | where the numbers come from, 500 ms averages, graph history |
| `settings.rs` | `Settings` ↔ `<user>/settings.toml` |
| `achievements.rs` | XDBF → list (PNG icons decoded), unlocks per profile, the toast queue and easing |
| `raster.rs` | the draw list on the CPU (frame dumps): same quads, nearest sampling, premultiplied over |
| `vk.rs` | `OverlayRenderer` (render pass over the swapchain image, WGSL → naga → SPIR-V pipeline, atlas upload), `GpuTimer`, renderer counters, `WindowDump` (`RECOMP_DUMP_WINDOW`) |

## Layout rules
- **Scale** `s = clamp(H/1080, 1.0, 1.2) × uiScale` (Auto = 1.0, or 1.5 above 1800 lines);
  `px = round(base × s)`; hairlines stay 1 px. A scale change empties the atlas.
- **Anchors**: stats in a corner at the margin (Settings › Stats corner), the panel at the right edge
  minus the margin, vertically centred, height `min(720, H/s − 32)`; the toast centred, 56 above the
  bottom. Nothing takes its width from W. Anchored to the swapchain, not the game image, so on 21:9
  the panels sit over the pillarbox bars.
- Default stats variant: compact under 900 lines, else expanded. Settings › Show stats defaults to Off.
- Draw order: scrim, stats, panel, toast. Premultiplied alpha.
- **Frame-rate target**: the graph and colour thresholds use the game's own frame rate (many 360
  titles swap every second vblank, i.e. 30 fps). Take it from `[title] target_fps` in `config/game.toml` (default 30) or
  measure it. Bars over 1.2 × target are warn; FPS text is white at ≥ 95 % of target and bad under 50 %.
  Meters: accent < 70 %, warn 70–89 %, bad ≥ 90 %.

## Input
F1 / Back+Start (0.5 s) toggle; ↑↓ / d-pad move focus, ←→ change, Enter / Space / A activate,
Q / E / LB / RB switch tabs, Esc / B close. The mouse hit-tests the same rounded rects that are drawn,
and the wheel scrolls. Footer hints switch to pad glyphs after pad input. OS key repeat is
swallowed except for the arrows (a held F1 must toggle once). `RECOMP_LOG_PAD=1` logs the combo's
progress.

## Toasts
In 280 ms (rise and scale on cubic-bezier(0.2, 0.8, 0.2, 1), 200 ms fade), ring pulse 700 ms, hold
4500 ms with a draining bar, out 400 ms. FIFO with a 250 ms gap; hold 2500 ms when more than three are
waiting. Toasts draw above the panel.

## Settings (`<user>/settings.toml`)
| row | wired to |
|---|---|
| Resolution (1x-4x), Frame limit, MSAA, Controller mapping, Keyboard bindings | stored, shown as SOON |
| VSync | the window's present mode (FIFO, or mailbox / immediate when off; swapchain recreated) |
| UI scale | `uiScale` |
| Show stats, Stats corner | the stats panel |
| Master volume | `apu::set_master_volume` |
| Music, Effects | `apu::set_category_volume` (XAudio voice categories; the game reads them back) |

`RECOMP_VOLUME*` in the environment override the stored volumes at startup.

## Achievements
- List: the XEX resource named after the title id is an XDBF blob. Namespace 1 holds the metadata
  (`XACH` rows of 0x24 bytes: id, name/description/unachieved string ids, image id, gamerscore,
  flags; bit 3 of flags = shown before it's earned), namespace 2 the PNG images, namespace 3 the
  string tables per locale (`XSTR`). Names may end in `\n` (trim them).
- Unlocks: XAPILIB's XUserWriteAchievements sends XGI message **0xB0008** through
  `XMsgStartIORequest(0xFB, …)` with `{count, XUSER_ACHIEVEMENT*}` (`{user index, id}` each). Titles
  may also import XamUserWriteAchievements; handle both. `xam.rs` hands each id to
  `overlay::unlock_achievement`.
- Persisted in `<user>/achievements/<XUID:016X>.toml` (`[[unlocked]] id, name, time`).
- The list shows the real icon once unlocked, a lock before, and "?" for secret ones.
- `RECOMP_UNLOCK_ACHIEVEMENT=2,5@900` unlocks ids at a presented frame (default 300) for testing.

## Rendering paths
- Window: `gpu/window.rs` blits the game frame, then `OverlayRenderer::record` builds the list and, if
  anything shows, records the atlas upload and one render pass with one indexed draw. When the overlay
  is hidden, nothing is built or recorded.
- Frame dumps: `gpu::dump_frame` asks `overlay::composite_for_dump` for a copy with the overlay (CPU
  raster). `RECOMP_OVERLAY=stats[:compact|full],panel[=settings|achievements],toast` forces elements
  on, and `RECOMP_OVERLAY_SIZE=3440x1440` letterboxes the frame first, so layouts at any resolution can
  be checked headless. A unit test renders the same list through Vulkan offscreen and compares it with
  the CPU raster.

## Stats sources
| value | source |
|---|---|
| fps, ms, 1 % low, graph | interval between the game's swaps; 1 % low = 99th percentile of the last 300 |
| CPU | process user + system time over wall time × cores (`/proc/self/stat`, `GetProcessTimes`) |
| GPU | busy time per renderer batch from `vkCmdWriteTimestamp` (`GpuTimer`, read without waiting) over wall time |
| RAM | RSS over `MemTotal` (Linux); working set over `GlobalMemoryStatusEx` (Windows) |
| VRAM | `VK_EXT_memory_budget` heap usage of the largest device-local heap |
| draws, resolves, pipelines, textures | the renderer's frame stats and cache sizes |

## Cost (first title, release, 1920x1080)
Stats only: ~35 µs a frame; full stats + panel + toast: ~90 µs. The frame rate is unchanged with the
overlay shown. Check yours with the `[overlay] build + record` log line.
