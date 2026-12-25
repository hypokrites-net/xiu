# Console references

The library tests under `snapshot::goldens` render known terminal cells with deterministic
bitmaps through the console texture and panel. The colour-grid test checks both the
transparent console and its presentation over the backdrop. Every scene also has exact
pixel probes that run before the PNG comparison.

Generate the references on Mesa lavapipe (Vulkan CPU) with
`LIMINAL_XIU_BACKEND=vulkan XIU_GPU_REQUIRED=1 XIU_DRAW_BLESS=1 cargo test --locked --offline -p xiu-render --lib snapshot::goldens -- --nocapture`.
Use `XIU_DRAW_GOLDENS_REQUIRED=1` for verification on Vulkan and GL. A failed comparison
writes its actual image and difference image under `target/xiu-draw-failures/`.

Nine scenes have only their pixel probes so far, and a line in the output says so: scene-line-height,
scene-history-top, scene-flat-reset, scene-turned-back, scene-near-refresh, scene-depth-chrome, question-close,
scrollback-view and ime-preedit. The command above draws their references too.
