# Page renderer update

The ten copied crates come from the revision in `crates/RENDERER.txt`.
Xiu's version and external dependencies stayed the same.

## Differences from the renderer

All recorded differences still apply. The sync tool accepted every fingerprint
and its subsequent check reproduced the copy exactly.

- The possessive name replacement identifies the renderer in ten manifests and two source comments.
- The engine name replacement keeps the private project name out of thread names.
- The tuple match in `columns.rs` expresses the same choices on Rust 1.89,
  which lacks the upstream match guard syntax.
- The 34 background scheme comments belong to a separate copy and stay with it.

All 98 renderer comment replacements in `tools/copied_differences.json` still
match. The table groups entries by the crate in their file name.

| Crate | Entries | Reason to keep the wording |
| --- | ---: | --- |
| CSS | 8 | Describe host sheets and hints without naming another translator, and keep the list of supported rules current. |
| Display list | 8 | Describe Xiu's drawing and format without referring readers to a separate command-line tool, transport or absent test fixtures. |
| DOM | 5 | Describe the local tree and script handling without private names and decision numbers. |
| Engine | 43 | Explain controls, input and worker limits without relying on another application's scripts, review notes or work dates. |
| Image | 2 | Identify the decoder and explain that Xiu draws the image. |
| Layout | 8 | Describe the implemented table, flex and grid layouts and tree diagnostics without obsolete support claims. |
| Paint | 2 | Identify the local painter and omit the separate test rasterizer. |
| Parse | 5 | Explain inert scripts and document modes and remove references to an absent conformance report. |
| Resource | 5 | Describe host resolution without browser build details and private review references. |
| Text | 12 | Describe the shared font stack, shaping limits and fixed test face without a separate browser bundle or external gap report. |

## Pictures

The six light and dark new-tab references and 150 page references passed
without PNG changes. Help uses the terminal menu and its existing tests. Three display lists changed at all three fixture scales.

- `page-forms` now clips both the value and hint to the 12-pixel field interior.
- `text-input` now clips the value to the 22-pixel interior. Both fixes prevent
  glyphs from spilling above and below the field through an unbounded clip.
- `page-table` paints the grey row in three cell areas of widths 67, 40 and 40.
  The areas meet along the collapsed borders and cover the same 147 pixels.

## Headless first frame

We tested whether any median increased by more than 5%. Run
`cargo test --locked -p xiu-app --bin liminal-xiu first_page_frame -- --ignored --nocapture`
with the same timing harness in both builds. The test profile uses a 900 by 700
snapshot on Vulkan (RTX 5090 Laptop), system fonts, the new-tab template or
two radial gradients and one conic gradient, each 200 by 200 CSS pixels.
Time includes page load, device creation, draw and readback. It excludes HTML
generation and PNG encoding. Discard round zero to warm the driver.
Times in milliseconds, rounded after computing the median change.

| Page | Scale | Before | After | Median change |
| --- | --- | --- | --- | --- |
| New tab | 1 | 759.2, 668.2, 791.7, 775.4, 801.1 | 787.5, 788.5, 855.3, 814.0, 817.2 | +4.991% |
| New tab | 1.25 | 865.7, 824.5, 1048.4, 966.0, 1113.2 | 976.0, 945.8, 1000.2, 1047.7, 1062.9 | +3.55% |
| Gradients | 1 | 1537.9, 1398.2, 1966.1, 2051.0, 1904.5 | 835.9, 824.0, 888.7, 860.2, 875.8 | -54.84% |
| Gradients | 1.25 | 1406.6, 1293.3, 1833.0, 1704.3, 1781.4 | 1696.5, 1702.7, 1718.6, 1730.1, 1871.6 | +0.84% |

The first result was close to the limit. Repeating all cases with the builds
in reverse order gave the following five-run medians in the same row order.

| Page | Scale | Before | After | Change |
| --- | --- | --- | --- | --- |
| New tab | 1 | 816.03 | 747.32 | -8.42% |
| New tab | 1.25 | 1039.42 | 949.93 | -8.61% |
| Gradients | 1 | 1893.18 | 801.79 | -57.65% |
| Gradients | 1.25 | 1736.41 | 1686.92 | -2.85% |

Startup varied considerably. Only the gradient gain at scale 1 was large
and consistent. The renderer batches integral scales and 1.5. It leaves
1.25 alone to preserve pixel coverage.

## Drawing a page

Preparation runs on a copy at the final scale with the device texture side
limit. The drawer consumes the generated pixel buffers during upload. Only
the packed list and its GPU views are reused until a repaint, scale change
or page replacement. The original list remains available to input and
selection. A page needing polygon rasterization uses Xiu's native polygon
layers, since an offscreen frame would reset the shared glyph pins.
