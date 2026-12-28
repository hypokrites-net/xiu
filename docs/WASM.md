# The folder explorer in a browser

This page looks at one question: how much of Xiu's [folder explorer](GUIDE.md#folders) could run in a browser today, as
WebAssembly that draws with wgpu, and what could not. Nothing here is built. No code and no dependency was added for it;
what is measured was measured on the tree as it is.

## The short answer

The explorer is a page: Xiu writes HTML for it, its own page engine lays that out, and wgpu draws the result. That half
is close to running in a browser. The other half, the folders themselves, cannot: a browser page may not read a disk,
start a program or open a plain network connection. **Reading folders needs a helper program on the computer**, and the
browser part would talk to it.

| Part | In a browser today |
| --- | --- |
| The page engine (HTML, CSS, layout, text, pictures, paint) | compiles for WebAssembly as it is |
| wgpu and the window library | compile for WebAssembly; the web backend of wgpu is not switched on |
| Xiu's drawer of pages | does not compile: two crates below it name the system |
| What somebody does in a folder tab (views, selection, keys, mouse, menus, questions) | plain Rust, but it starts threads and asks the clock |
| Copying, moving, deleting | the same, and every step is a call to a place with folders |
| The folders of this computer, SFTP, FTP, shares | not possible: disk, programs and sockets |
| Opening a file with its program, a terminal here, attaching a folder, the recycle bin | not possible from a page |
| Dragging to and from other programs, the clipboard | only what the browser itself offers |

## What was measured

All on Windows 11, with the Rust target `wasm32-unknown-unknown` and the locked dependencies, by
`cargo check --target wasm32-unknown-unknown --locked --offline -p <crate>`.

| Crate | Result |
| --- | --- |
| the page engine, `lhtml-engine`, with the nine `lhtml-*` crates below it | compiles |
| `wgpu` 30.0.2 | compiles |
| `winit` 0.30 | compiles |
| `xiu-core` | 2 errors: the list of drives has a part for Windows and one for Unix, and none for anything else |
| `xiu-glyphs` | 8 errors: its cache of glyphs on the disk names the folders of the system |
| `xiu-draw`, `xiu-render` | not reached: they need the two crates above |

The explorer is a part of the program `xiu-app`, in `crates/xiu-app/src/window/files`. By what its files need:

| Files | Lines | Bytes | Needs |
| --- | ---: | ---: | --- |
| `explorer`, `view`, `page`, `pointer`, `names`, `icons`, `kept`, `source` | 6,337 | 262,109 | nothing of the system but threads and the clock |
| `jobs` (copy, move, delete) | 931 | 33,003 | a thread for each job |
| `local`, `places`, `share`, `outside`, `give_out` | 1,757 | 63,486 | the disk and the system |
| `sftp`, `knock`, `attach` | 965 | 34,363 | the SSH client of the system, in a tab |
| `ftp` | 772 | 27,956 | plain network connections |

So about two thirds of the explorer's own code, 7,268 of 10,762 lines, has nothing in it that a browser forbids.

**The size of a WebAssembly file could not be measured.** Such a file needs an entry point that calls the engine and the
drawer, and that entry point is the code this page does not write. Building a library alone for the web gives a file with
nothing in it, because nothing is called. The number that matters, the download for the page engine with wgpu and one
font, stays unknown until somebody writes that small program.

## What would have to be written

**A program for the web**, beside `xiu-app` and not instead of it: a canvas, a wgpu surface on it, the page engine, and
the explorer's logic. `xiu-app` itself cannot be that program. Its window knows terminals, pseudo-terminals, the system's
clipboard and Windows and Linux directly.

**The explorer as a crate of its own.** Today it reaches into the window (`Xiu`), the tabs and the profiles. The part that
decides what happens in a folder tab, and the page it writes, would have to stand alone, with the window on one side and
the places with folders on the other. The second cut exists already: everything the explorer asks of a place goes through
one small interface, `Source`, with fourteen calls (list a folder, facts of a file, read, write, make, rename, delete and
a few more). Paths are bytes and nothing else crosses it.

**No threads and no clock as they are.** The explorer starts a thread for each question to a place and for each job, and
waits on channels. WebAssembly in a browser has no such threads without special headers on the server, and
`std::time::Instant` does not work there. The calls would become asynchronous, or the logic would run in a web worker.

**A web backend for wgpu.** The workspace builds wgpu with Vulkan and OpenGL ES. A browser needs its `webgpu` feature, or
`webgl` for browsers without WebGPU. That is a change of features, but it brings the crates that speak to the browser
(`wasm-bindgen`, `web-sys`, `js-sys`), which are new dependencies.

**Fonts.** The page engine finds the fonts of the system. A browser gives a page no font files, so at least one font
would be sent along, and it would be the larger part of a small download. The repository has no font file today.

**The two crates that do not compile.** `xiu-core` needs a third, empty answer to "which drives are there", and
`xiu-glyphs` a cache that is not on a disk. Both are small.

## The helper

The helper is a small program on the computer whose folders are shown. It would hold what cannot move: the `Source` for
this computer, and with it SFTP through the system's SSH client, FTP, and shares through the system. The browser part
would have one more `Source`, which sends each of the fourteen calls to the helper and waits for the answer. A file is
read in pieces of at most 256 KiB already, so nothing large has to cross in one message.

What the helper must not become is a way for any web page to read the disk. It would listen on this computer only,
answer only the one page that knows a secret made at its start, check where a request comes from, and keep every rule
the explorer has now: a name is only text, a link is not followed out of its place, nothing is written over without a
question, and deleting where there is no recycle bin is for good and says so. A password would still be asked for by the
program that needs it, the SSH client or the system, and not by the page.

Without a helper a browser offers two things of its own. A person can pick one folder and give the page access to it, in
some browsers only, and the page can take files that are dropped on it. That is enough to look into a folder, and not
enough for an explorer: no drives, no other computers, no moving between places.

## What a person would notice

- No terminal in a folder, no attaching, no "open with the program of the system". A file would be downloaded by the
  browser instead.
- Copy and paste of text only with the browser's permission, and no dragging of files out of the page into other
  programs.
- The keys that a browser keeps for itself, such as `Ctrl+L`, `Ctrl+T`, `Ctrl+W` and `F5`, would not reach the explorer.
- Text would be drawn by Xiu's engine and not by the browser, so a screen reader would see a picture unless the page
  also wrote what it shows for it.
