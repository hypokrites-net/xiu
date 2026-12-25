# Contributing

Reports are as welcome as code. A good report says what you did, what you saw and what you expected. If a program looks
wrong in Xiu, the best report is a short `printf` line that shows it, with a word on what another terminal does.

## The rule

For what programs print and what keys send, Xiu follows xterm, and for its keyboard protocol kitty. A difference on
purpose needs a reason, and a line in [docs/CAPABILITIES.md](docs/CAPABILITIES.md).

Nothing that a program prints may run a command or read the clipboard. A question that allows a program something, or
pastes several lines, has "no" as the answer that `Enter` gives.

## Before you send a change

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The tests open no window and need no graphics card.

- Each change of behaviour has a test that fails without it.
- No code may look for a test: no special case that only a test meets.
- Try it on Windows and on Linux, or say which one you could not try.
- A new library needs a good reason and a permissive licence: see [below](#licences-of-libraries).
- Do not copy from terminals under the GPL.
- A comment gives its reason in words, without numbers of tasks or dates. With Python 3.11 or newer
  `python tools/check_public_tree.py --me` finds such marks, and what else does not belong in a public repository, for
  example your own name, paths of your computer, or keys.

The terminal itself, without window or shell, is in `crates/xiu-term`. The window and its tabs are in `crates/xiu-app`,
the start of shells in `crates/xiu-pty`, the drawing in `crates/xiu-render`, and the program `xiu` in `crates/xiu-cli`.

`crates/lhtml-*`, which draw HTML pages, and `crates/xiu-demos`, the moving backgrounds, are copies that
`tools/sync_renderer.py` and `tools/copy_backgrounds.py` make from two repositories that are not public.
[RENDERER.txt](crates/RENDERER.txt) says which state of the page renderer is here. A change in these crates is lost with
the next copy, so please open an issue instead.

## Licences of libraries

`deny.toml` lists the licences that are accepted. `cargo deny check` compares the libraries with it, and with the list
of known weaknesses that RustSec keeps.

[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) names every library in the programs, with its licence text. Write it
again after each change of `Cargo.lock`:

```sh
cargo metadata --format-version 1 --locked --filter-platform x86_64-unknown-linux-gnu > target/linux.json
cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc > target/windows.json
cargo run -p xiu-package --locked -- notices THIRD-PARTY-NOTICES.md --cargo-lock Cargo.lock --linux target/linux.json --windows target/windows.json
```

With `--check` before the file name the last command only says whether the page is up to date. A test sees a library that
came, went or changed its version. Where the package of a library has no licence text,
[crates/xiu-package/texts](crates/xiu-package/texts/README.md) keeps it.

## Your contribution

With your change you agree to its publication under the licence of this repository, [BSD 3-Clause](LICENSE).
