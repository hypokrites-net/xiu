# Test pictures

## Display lists

All of them are our own work. The display lists were made with the page renderer's command line program, which is not in
this repository: the pages are laid out with its fixed test font. The pictures beside them were drawn from the same lists
by its own software painter, with tiny-skia, so the drawing on the graphics card is held against another one.

| File | What |
| --- | --- |
| hello.lhdl, hello.png | a page with a small picture, a box and text, 320 × 240 |
| table.lhdl, table.png | a page with a bar, a table and boxes, 460 × 300 |
| marker.png | the picture of `hello`: 2 × 2, drawn at 16 × 16 |
| every-item.lhdl | one of each item of the format 0.2, which Xiu still reads |
| red.jpg | 8 × 8 pixels of one red |

## The page set

`pages` has 50 small HTML pages. A comment in each says what should be seen. 40 show one thing each. The ten called
`page-*` are pages as people write them: text, a table, flex, a grid, a form, lists, pictures, columns, a long page and
one from right to left. The test in `xiu-app` loads each one as Xiu does, with a fixed test font whose letters are black
squares, and compares

- the whole display list with `NAME.json`, at the scales 1, 1.5 and 2,
- the drawn picture with `NAME@SCALE.png`. No channel of any pixel may differ by more than 2 of 255. Without a graphics
  driver this part is left out, and the test says so; `XIU_GPU_REQUIRED=1` makes that a failure.

```sh
cargo test --locked -p xiu-draw --test page_set
cargo test --locked -p xiu-app frozen_page_set -- --nocapture
```

After an intended change, write the files of one page anew by running the second command with `XIU_BLESS_PAGE=NAME`, and
look at them before you commit. The pictures were made on Windows with Vulkan; Mesa's llvmpipe on Linux gives the same
within those 2 steps.
