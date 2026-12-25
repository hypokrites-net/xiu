# Making and installing a release

This page is for people who give out finished programs of Xiu. If you build it for yourself, you need none of this: see
the [README](../README.md#installing-and-going-back).

The tool is `xiu-package`. `cargo build --release --locked -p xiu-package` builds it into `target/release`. It works on
finished programs. It builds, downloads, signs and starts nothing.

**Only releases are packaged**, from version 1.0.0 on. The tool refuses an alpha such as 1.0.0a, which is given out as
source. It also stops while the [licence text of a library](#the-notices) is missing.

- [What a release has](#what-a-release-has)
- [Making one](#making-one)
- [Evidence](#evidence)
- [Installing](#installing)
- [Windows, for one user](#windows-for-one-user)

## What a release has

- `liminal-xiu`, the window, and `xiu`, which gives it commands. On Windows also `xiu-package`, because the list of
  installed apps needs a program that uninstalls.
- `NOTICES.txt`, the licences.
- `manifest.json`, the version, the system, and the size and SHA-256 of every other file. It shows damage. It is not
  signed, so it does not show who made it.

The systems are `linux-x86_64` and `windows-x86_64`. On Linux the programs need a glibc that is not older than on the
computer that built them, and what the [README](../README.md#what-you-need) names.

### The version

A release has four numbers, such as 1.0.0.417. The first three are the version in `Cargo.toml`, and the programs show
them. The third is even; an odd one is for development and is refused. The fourth counts the builds and is only in the
manifest. None is above 65535.

### The notices

`NOTICES.txt` has the licence of Xiu, and every library in the programs with its licence and the text of it. It is made
from `Cargo.lock` and the packages of the libraries, as [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md) is. The tool
stops when a licence is not in the list of `deny.toml` or when a text is missing. [Where missing texts are
kept](../crates/xiu-package/texts/README.md) also says which one is missing now, and how the notices of another Rust get in.

## Making one

1. Build with the locked libraries and with Rust 1.100.1, whose notices the tool has. It refuses programs that another
   Rust built. On Linux:

   ```sh
   rustup toolchain install 1.100.1 --profile minimal
   cargo +1.100.1 build --release --locked -p xiu-app -p xiu-cli
   ```

   On Windows link the C runtime in, so that nobody needs the Visual C++ redistributable. In PowerShell:

   ```powershell
   $env:RUSTFLAGS = '-C target-feature=+crt-static'
   cargo +1.100.1 build --release --locked --target x86_64-pc-windows-msvc -p xiu-app -p xiu-cli -p xiu-package
   Remove-Item Env:RUSTFLAGS
   ```

   The programs are then in `target/x86_64-pc-windows-msvc/release`. The next steps refuse a program that still needs the
   redistributable.
2. Copy the programs into a new folder, here `build`. Nothing else may be in it.
3. Write down what they are made from. For Windows the target is `x86_64-pc-windows-msvc`:

   ```sh
   cargo metadata --format-version 1 --locked --filter-platform x86_64-unknown-linux-gnu > metadata.json
   ```
4. Write the notices and the manifest, and check the folder. For Windows the system is `windows-x86_64`:

   ```sh
   xiu-package manifest build --version 1.0.0.417 --system linux-x86_64 --cargo-toml Cargo.toml --cargo-lock Cargo.lock --metadata metadata.json
   xiu-package verify build
   ```
5. Make the package in an empty folder, on Linux here `tree`. The prefix is `usr/local` or `.local`:

   ```sh
   xiu-package stage-linux build tree --prefix .local
   ```

   On Windows, here in `package`:

   ```powershell
   xiu-package stage-windows build package
   ```

`verify` wants every file of the manifest, unchanged, and none more. It works on the finished packages too.

The Windows package is one flat folder: the programs, `liminal-xiu.ico`, `NOTICES.txt` and `manifest.json`. The Linux
tree has these files below the prefix:

```text
bin/liminal-xiu, bin/xiu
share/applications/liminal-xiu.desktop
share/icons/hicolor/{16x16,22x22,24x24,32x32,36x36,48x48,64x64,128x128,256x256}/apps/liminal-xiu.png
share/icons/hicolor/scalable/apps/liminal-xiu.svg
share/doc/liminal-xiu/NOTICES.txt
share/liminal-xiu/manifest.json
```

The tool draws the icon itself, in [icon.rs](../crates/xiu-package/src/icon.rs). `xiu-package icon OUT` writes only the icon
and the desktop entry, into the folder OUT. The picture in the README is the PNG of 256 pixels.

## Evidence

[This table](../crates/xiu-package/src/evidence/REQUIREMENTS.md) lists what is checked on each system before 1.0.0.
`xiu-package evidence` keeps a record of each check and says what is proven, failed, missing or from an older commit.

A record is made from a text file with the output of the check: a header, an empty line, the output, and the exit code.
For the tests on Linux:

```sh
commit=$(git rev-parse HEAD)
mkdir -p release/evidence
{
  printf 'xiu-evidence-output 1\ncommit %s\nsystem linux-x86_64\nbuild 1.0.0.417\nitem tests\n\n' "$commit"
  status=0
  cargo test --locked --workspace --no-fail-fast --color never -- --show-output || status=$?
  printf '\nxiu-evidence-exit %s\n' "$status"
} > release/tests-linux.txt 2>&1
xiu-package evidence add release/evidence "$commit" tests "$(date -u +%Y-%m-%dT%H:%M:%SZ)" cargo release/tests-linux.txt
xiu-package evidence check release/evidence "$commit" build-linux/manifest.json build-windows/manifest.json
```

| Item | Command |
| --- | --- |
| `tests` | as above |
| `clippy` | `cargo clippy --locked --workspace --all-targets --color never -- -D warnings` |
| `performance` | `liminal-xiu perf check --run` |
| `page-set` | `cargo test --locked --color never -p xiu-app frozen_page_set -- --show-output`, with `XIU_GPU_REQUIRED=1` |

A check by hand has a line `observed: WHAT WAS SEEN` in place of the output, and 0 or 1 as the exit code. A part that was
left out is named in a line `xiu-evidence-skip: NAME`. `--exception NAME REASON` adds the reviewer's name and reason to a
record; it does not make a failed check pass. Write nothing private into a record, because `check` prints it.

## Installing

| Command | What it does |
| --- | --- |
| `xiu-package install PACKAGE ROOT` | installs where nothing is installed yet |
| `xiu-package upgrade PACKAGE ROOT` | installs a newer version and keeps the one before |
| `xiu-package rollback ROOT` | goes back to the version before |
| `xiu-package uninstall ROOT` | removes it |

PACKAGE is `tree/.local` on Linux and `package` on Windows. ROOT is a folder that exists, such as the `.local` in your
home. The tool asks for no rights: for `/usr/local` start it with them. Run one at a time. On Windows use
[`user`](#windows-for-one-user) instead, which adds the Start menu and the list of installed apps.

It changes no `PATH`, no login shell and no default terminal. After it you have to:

- have `ROOT/bin` (Linux) or `ROOT/liminal-xiu/current` (Windows) in the `PATH` of your session. The desktop entry
  finds the program through it, and a desktop hides the entry when it does not;
- sign out and in if the entry or the icon does not show;
- close open windows of Xiu to start the new version.

### On the disk

```text
ROOT/lib/liminal-xiu/versions/1.0.0.417/…     the package as it was verified (Windows: ROOT/liminal-xiu/versions)
ROOT/lib/liminal-xiu/current                  a link to the version in use
ROOT/bin/liminal-xiu, ROOT/share/…            links through current, one per file (Linux only)
```

A package is written to `incoming` beside `versions`, synced, and renamed to its version. Then `current` is pointed
to it in one step. A stop at any moment, a loss of power too, leaves the old version or the new one, whole. Run the
same command again to finish and to clear what the stopped one left.

- A file of yours at a name the package needs stops the command before it changes anything.
- An upgrade keeps the version before it and removes older ones. A file that cannot be removed, such as a running
  program on Windows, keeps its whole version: the tool names it, and the next upgrade takes it.
- An uninstall is refused on Windows while a Xiu of any version runs. It ends no program.
- An uninstall removes what a manifest there names and what is unchanged. It names what it leaves. Empty folders
  outside `lib/liminal-xiu` stay.
- Profiles and the window's place are [elsewhere](GUIDE.md#where-the-settings-are) and are never touched.

## Windows, for one user

```powershell
xiu-package user install PACKAGE
xiu-package user upgrade PACKAGE
xiu-package user rollback
xiu-package user uninstall
```

They need no administrator. The files go below `Programs` in your local application data (`%LOCALAPPDATA%`), in the
folder `liminal-xiu` as described above. Around them are three entries of yours:

| Entry | Where | What |
| --- | --- | --- |
| Start menu | `Liminal Xiu.lnk` in your Start menu's `Programs` | starts Xiu in your user folder |
| Installed apps | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\LiminalXiu` | name, version, size, icon and the uninstall command |
| Run box | `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\liminal-xiu.exe` | `liminal-xiu` starts from Windows+R |

All three name files below `current`, so they are right after an upgrade or a rollback. Nothing else of the
computer changes: no `PATH`, no file type, no service, no scheduled task, nothing for other users. For the `xiu`
command add `liminal-xiu\current` to your `PATH` yourself.

- **An entry of somebody else** stops an install, an upgrade and a rollback before the first change. An uninstall
  leaves it and says so. The entries are ours when they name this installation's folder.
- **A stopped run** leaves the old or the new files whole. Run the same command again to finish.
- **Uninstalling from Windows' settings** opens a console, does it and waits for Enter. Windows does not remove a
  running program, so the tool moves its own file to your temporary folder and names it. That file is the only one
  left. The entry in the list goes last.
- **Your settings stay:** profiles in `%LOCALAPPDATA%\Liminal\Xiu` and the window's place in
  `HKCU\Software\Liminal\Xiu`.
- **Folders:** Windows is asked where they are, so a redirected one works on any drive of the computer. A network
  folder is refused for the programs, because `current` is a junction. So is a folder so long that a path would
  reach 260 characters, with which Windows starts nothing. `--programs FOLDER` and `--menu FOLDER` choose others.
