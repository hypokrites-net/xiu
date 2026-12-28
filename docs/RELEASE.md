# Making and installing a release

This page is for people who give out finished programs of Xiu. If you build it for yourself, you need none of this: see
the [README](../README.md#installing-and-going-back).

The tool is `xiu-package`. `cargo build --release --locked -p xiu-package` builds it into `target/release`. It works on
finished programs. It builds, downloads, signs and starts nothing.

**Only release candidates are packaged:** versions with a second number of 1 or more and an even third one, such as 1.1.0b
and 1.2.0. The tool refuses x.0, which is an alpha and given out as source, and an odd third number, which is a build in
development. It also stops while the [licence text of a library](#the-notices) is missing.

- [What a release has](#what-a-release-has)
- [Making one](#making-one)
- [Evidence](#evidence)
- [Installing](#installing)
- [Windows, for one user](#windows-for-one-user)
- [The setup for Windows](#the-setup-for-windows)

## What a release has

- `liminal-xiu`, the window, and `xiu`, which gives it commands. On Windows also `xiu-package`, because the list of
  installed apps needs a program that uninstalls.
- `NOTICES.txt`, the licences.
- `manifest.json`, the version, the system, and the size and SHA-256 of every other file. It shows damage. It is not
  signed, so it does not show who made it.

The systems are `linux-x86_64` and `windows-x86_64`. On Linux the programs need a glibc that is not older than on the
computer that built them, and what the [README](../README.md#what-you-need) names.

### The version

A version is MAJOR.MINOR.SUB. MINOR says what it is: 0 an alpha with the letter a, 1 a beta with the letter b, 2 or more a
release without a letter. SUB is even; an odd one is for development. A fourth number may count the builds. None is above
65535.

| Version | In `Cargo.toml` |
| --- | --- |
| 1.1.0b | `1.1.0-beta` |
| 1.1.0.12b | `1.1.0-beta.12` |
| 1.2.0 | `1.2.0` |
| 1.2.0.417 | `1.2.0`; the 417 is only in the manifest, and the programs do not show it |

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
   xiu-package manifest build --version 1.2.0.417 --system linux-x86_64 --cargo-toml Cargo.toml --cargo-lock Cargo.lock --metadata metadata.json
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
6. For Windows make the setup file, in a folder that exists:

   ```powershell
   xiu-package setup package out
   ```

   It writes `out/liminal-xiu-1.2.0.417-setup.exe` and prints its SHA-256, which is published beside it. The front of the
   file is `xiu-setup.exe`, which step 1 built beside `xiu-package.exe`; do not copy it into `build`. On Linux name it with
   `--program FILE`. The same package and the same front give the same bytes.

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

[This table](../crates/xiu-package/src/evidence/REQUIREMENTS.md) lists what is checked on each system before a release.
`xiu-package evidence` keeps a record of each check and says what is proven, failed, missing or from an older commit.

A record is made from a text file with the output of the check: a header, an empty line, the output, and the exit code.
For the tests on Linux:

```sh
commit=$(git rev-parse HEAD)
mkdir -p release/evidence
{
  printf 'xiu-evidence-output 1\ncommit %s\nsystem linux-x86_64\nbuild 1.2.0.417\nitem tests\n\n' "$commit"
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
ROOT/lib/liminal-xiu/versions/1.2.0.417/…     the package as it was verified (Windows: ROOT/liminal-xiu/versions)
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
command add `liminal-xiu\current` to your `PATH` yourself, or use [the setup](#the-setup-for-windows), which offers it.
An uninstall takes this folder out of your `PATH` again if it stands there in full, without a variable such as
`%LOCALAPPDATA%`, and a shortcut to Xiu named `Liminal Xiu.lnk` off your desktop.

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
  reach 260 characters, with which Windows starts nothing. `--programs FOLDER`, `--menu FOLDER` and `--desktop FOLDER`
  choose others.

## The setup for Windows

`liminal-xiu-VERSION-setup.exe` is a small program with the package behind it. It does what `xiu-package user` does, for
the same account and in the same folders, and asks for no administrator. It uses no network.

- **A double click** opens one window with the version and the folder, a box for a shortcut on the desktop (off) and one
  for your `PATH` (on), **Install** and **Cancel**, and afterwards **Start**. On an upgrade or a repair the boxes show what
  is there now.
- **What is installed already:** an older version is upgraded and stays for a rollback. The same one can be repaired or
  uninstalled; a repair replaces files that you changed. A newer one is replaced only after a second question.
- **While Xiu runs**, or another setup works in the same folder, nothing is changed. The window says so and waits. It ends
  no program.
- **When something fails** the version in use stays. Only if the files are through and an entry cannot be written, the new
  one is in use already; the setup says which. Every file is held against the manifest before the first one is written, and
  all go below `liminal-xiu` only. Start the setup again to finish, or to uninstall what is left.
- **An uninstall keeps your settings** and says where they are.

The file is not signed, so Windows may say "Windows protected your PC" and name an unknown publisher; **More info** and
then **Run anyway** start it. Before that, compare what `Get-FileHash liminal-xiu-VERSION-setup.exe` prints in PowerShell
with the published SHA-256, and delete the file if they differ.

### Without a window

| Word | What it does |
| --- | --- |
| `/quiet` | installs, upgrades or repairs without a window and without a question |
| `/uninstall` | uninstalls; with `/quiet` without a window |
| `/dir FOLDER` | installs below FOLDER, in `FOLDER\liminal-xiu`. The folder is made if only its last part is missing |
| `/log FILE` | adds what was done, and the exit code, to FILE |

A first `/quiet` puts Xiu into your `PATH` and no shortcut on the desktop; a later one leaves both as they are. Without
`/dir` the setup works on the installation that Windows lists, wherever it is.

| Exit code | Meaning |
| --- | --- |
| 0 | done |
| 1 | it failed; the log says why, and which version is installed if that could be read |
| 2 | a word is wrong, or the log cannot be written |
| 3 | the window was closed before anything was done |
| 4 | Xiu runs, or another setup does; nothing was changed. `/quiet` does not wait |
| 5 | a newer version is installed; nothing was changed |
| 6 | there was nothing to uninstall |
| 7 | the setup file is damaged |

PowerShell does not wait for a program with a window. This does, and gives the code:

```powershell
(Start-Process .\liminal-xiu-1.2.0-setup.exe '/quiet /log setup.txt' -Wait -PassThru).ExitCode
```

### For another program

The setup knows Xiu by two files only, so another program of ours can take it over with a copy of
`crates/xiu-package`:

1. [product.rs](../crates/xiu-package/src/product.rs): the names, the programs of the package, the shortcut, the two
   registry entries and where the settings are. Give each entry a name of its own, or the two programs take each other's.
2. [icon.rs](../crates/xiu-package/src/icon.rs): `ico` is the icon file in the package, `resource` the same for the linker.
3. Rename the crate and its two programs, `TOOL` in `product.rs` with them: the entry in the list of installed apps
   starts it with `user uninstall`. `xiu-package setup` looks for the front by its file name, in
   [main.rs](../crates/xiu-package/src/main.rs).
4. Other files, such as a manual, are added where the package is made: `stage` in
   [windows.rs](../crates/xiu-package/src/windows.rs) writes them and names them in the manifest. The setup installs,
   repairs and removes what the manifest names, whatever it is. Every file lies in the one folder.
5. A further entry in the registry belongs into `enter` and `uninstall` in the same file, with its owner checked in
   `check_entries`.

[setup.rs](../crates/xiu-package/src/setup.rs), its [pages](../crates/xiu-package/src/setup/dialog.rs) and the
[window](../crates/xiu-package/src/bin/xiu-setup/window.rs) stay as they are. Which versions are packaged is in
[version.rs](../crates/xiu-package/src/version.rs).

`XIU_SETUP_PICTURES=FOLDER cargo test -p xiu-package --bin xiu-setup -- --ignored` writes pictures of the pages into
FOLDER on Windows.
