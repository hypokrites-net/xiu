# Measuring Xiu

Measure a release build: `cargo build --release --locked -p xiu-app`. The commands below use `liminal-xiu` for the
program in `target/release`.

## A session of your own

Set `XIU_PERF` to a file that does not exist yet, use the window, and close it. Xiu then writes the file. `perf summary`
prints a table of it.

```sh
XIU_PERF=window.json liminal-xiu
liminal-xiu perf summary window.json
```

```powershell
$env:XIU_PERF = 'window.json'; liminal-xiu; Remove-Item Env:XIU_PERF
liminal-xiu perf summary window.json
```

[Perfetto](https://ui.perfetto.dev) shows the file as a picture. It holds times and numbers, and nothing of what you
typed or what was on the screen.

- Times are in microseconds and measured on the processor. What the graphics card does is not measured.
- `input.to_pty_write` ends when the program gets the key. `input.to_present_estimate` goes from a key or click to the
  next picture, whether or not that shows its effect.
- `frame.draw` is the work for one picture. Waiting for the screen is part of taking and presenting it.
- A number of dropped events other than zero means that the recording is not complete. Take a shorter session.

## Fixed work

These run without a window, a shell or a graphics card:

```sh
liminal-xiu perf run echo
liminal-xiu perf check --run
```

| Work | What it does |
| --- | --- |
| `echo` | one key, its echo, and the picture after it |
| `echo-busy` | the same while three other tabs print |
| `fullscreen` | redraws a screen of 240×67 cells in full colour |
| `dense` | fills a screen with coloured text, Chinese characters and emoji |
| `search` | searches 10,000 rows |
| `switch` | goes through ten full tabs |
| `resize` | changes the size with a full history |
| `scroll`, `cat`, `paste` | only read: 100,000 rows, a file of 19 MB, a paste of 1 MiB |

`perf run` writes `xiu-WORK.json` into the present folder, with a number behind the name if there is one already.

`perf check --run` does the first seven three times each. It fails when the middle result is slower than the limits in
`crates/xiu-perf/src/trace/limits.rs`. `perf check FILE...` does the same with recordings. The limits are wide, so that
only a clear loss of speed fails, and those for Linux are estimates. On Linux `perf check --calibrate` proposes new ones,
if the computer is quiet enough; it changes no file.

## Pictures without a window

```sh
liminal-xiu --snapshot picture.png --bench 10
```

This needs a graphics card or a driver that draws in software. It draws one picture into the file, then pictures for ten
seconds, and prints how long they took. `XIU_BENCH_TURNED=1` turns the text in space for it.
`XIU_SNAPSHOT_CACHE_DIR=FOLDER` keeps the drawn letters in that folder, as the window does in its own: the second start
shows what that saves.

## Memory

```sh
cargo run --release --locked -p xiu-perf --example memory
```

This opens ten tabs, fills them beyond the limits of the history, changes their size, closes them, and does so six
times. It fails above 448 MiB on Windows or 640 MiB on Linux at the peak, or above 64 MiB after the tabs are closed.
On the computer where the limits were set it was 361 and 537 MiB at the peak, and 37 and 52 MiB after the last round.

`cargo test -p xiu-perf --test memory` does the same in small and counts every allocation.
`cargo bench -p xiu-term --bench perf` measures what the recording itself costs.
