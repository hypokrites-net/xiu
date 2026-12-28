<img src="docs/liminal-xiu.png" width="128" height="128" alt="The icon of Xiu: 修 in white, its last stroke blue">

# Xiu

Xiu is a terminal for Windows and Linux. It opens a window with tabs in which your shell and your command line programs
run, and draws it with the graphics card. It is written in Rust. The title of the window is "Liminal 修"; 修 is read
*xiu*.

**This is an alpha.** The last release is 1.0.0a; `xiu --version` names the build you have, and an odd third number, as in
1.0.1.8a, is a build in development. It is good enough to try, and it still has faults. Keep your present terminal at
hand.

## What it can do

- Tabs with your shell, WSL (on Windows), or another computer over SSH or Telnet. A profile keeps the settings of a kind of tab:
  what it starts, the folder, colours, font and history.
- The usual ways to select, copy and paste, with a question before a paste that could run several commands.
- Search in the history, links you can open, and a window that can be used without the mouse.
- Programs get 256 and 24-bit colours, mouse reports, and the kitty keyboard protocol.
  [docs/CAPABILITIES.md](docs/CAPABILITIES.md) has the details.
- A small program, `xiu`, that gives commands to an open window, for example to open a tab.
- Local HTML pages, shown without scripts and without the network, and the few websites that you choose, without scripts
  and cookies.
- Classic mode: one shell drawn as text inside another terminal, for computers without a usable graphics card.

## Known limits

- Two colour palettes beside the default, `amber` and `ice`. You cannot define your own colours.
- The keyboard shortcuts cannot be changed.
- No split panes. Use tabs or several windows.
- A new tab opens in the folder of its profile, not in the folder of the tab you are in.
- No pictures in the terminal (sixel, iTerm2 or kitty graphics).
- Notifications that programs send are ignored, and their progress reports are not shown.
- The joined signs of programming fonts, for example for `!=`, are not drawn.
- An SSH tab takes keys only from your SSH agent. It does not read your SSH configuration and cannot ask for a
  password. In an ordinary tab, the command `ssh` works as you know it.
- Screen readers, high contrast and input methods, such as those for Japanese, are supported in the code but were not yet
  tried on real desktops.
- HTML pages have [faults of their own](docs/PAGES.md#known-faults-of-pages).
- Only x86-64 computers. No macOS, no ARM.
- An alpha has no ready-made programs to download. From 1.1 on, versions with an even third number get a
  [setup for Windows](#the-setup-for-windows). Nothing is signed.

## What you need

- Windows 10 version 1809 or newer, or Linux with glibc.
- A driver for Vulkan or OpenGL. Without one there is Classic mode.
- On Linux Wayland or X11, `libxkbcommon` and a monospace font. For X11 also `libX11`, `libX11-xcb`, `libxcb`,
  `libXcursor`, `libXi` and `libxkbcommon-x11`. A usual desktop has most of these.

## Building

You need Rust 1.89 or newer from [rustup](https://rustup.rs) and a C compiler: on Windows the "Desktop development with
C++" part of the Visual Studio Build Tools, on Linux `gcc`. The first build fetches the libraries that Xiu uses.

```sh
git clone https://github.com/hypokrites-net/xiu
cd xiu
cargo build --release --locked -p xiu-app -p xiu-cli
```

This makes two programs in `target/release`: `liminal-xiu`, the terminal, and `xiu`, which gives it commands. With
`--no-default-features` at the end the terminal is built without the HTML pages, and is smaller.

## Starting

```sh
target/release/liminal-xiu          # Linux
target\release\liminal-xiu.exe      # Windows
```

The window opens with a row of tabs at the bottom, and tab 1 is a page on which you choose what to open. `Enter` opens your
shell: Windows PowerShell on Windows, the shell of your account on Linux. `Ctrl+Shift+T` opens the next tab. `λ` at the
left of the row, or `` Ctrl+Shift+` ``, brings up a shell that belongs to the window and puts it away again. **Menu**, at
the top left, has the settings.
[docs/GUIDE.md](docs/GUIDE.md) explains the rest.

To try Xiu without leaving settings behind, let it keep them in a folder that you delete afterwards:

```sh
LIMINAL_XIU_STATE="$PWD/xiu-trial" target/release/liminal-xiu
```

```powershell
$env:LIMINAL_XIU_STATE = "$PWD\xiu-trial"; target\release\liminal-xiu.exe
```

## Installing, and going back

### The setup for Windows

A release candidate, such as 1.1.0b or 1.2.0, comes with one file, `liminal-xiu-VERSION-setup.exe`. A double click
installs Xiu for your account alone, without an administrator and without the network. Started again it repairs or
uninstalls, and the setup of a newer version upgrades. Your settings stay in every case.

The file is not signed, so Windows may say "Windows protected your PC" and name an unknown publisher; **More info** and
then **Run anyway** start it. Before that, compare what `Get-FileHash liminal-xiu-VERSION-setup.exe` prints in PowerShell
with the SHA-256 published beside the file, and delete the file if they differ.

[docs/RELEASE.md](docs/RELEASE.md#the-setup-for-windows) has its command line.

### From the source

This puts both programs into Cargo's folder for programs, `.cargo/bin` in your home folder, which rustup adds to `PATH`:

```sh
cargo install --path crates/xiu-app --locked
cargo install --path crates/xiu-cli --locked
```

Windows shows the icon that is in the programs. A Linux desktop looks for it, and for Xiu's entry in its menu, in
`.local/share`. This puts both there:

```sh
cargo run --locked -p xiu-package -- icon target/icon
mkdir -p ~/.local/share
cp -r target/icon/share/. ~/.local/share/
```

A desktop hides the entry while `liminal-xiu` is not in the `PATH` of your session. If it does not appear, sign out and in
once.

Xiu does not make itself your default terminal and does not change your shell. To go back, close it and use your old
terminal. To remove it:

```sh
cargo uninstall xiu-app xiu-cli
```

Then delete [what Xiu wrote](docs/GUIDE.md#where-the-settings-are), and on Linux the entry and the icon:

```sh
rm ~/.local/share/applications/liminal-xiu.desktop ~/.local/share/icons/hicolor/*/apps/liminal-xiu.*
```

## Reporting a fault

Open an issue at <https://github.com/hypokrites-net/xiu/issues> with

- what `liminal-xiu --version` prints, and your system,
- what you did, what you expected and what you saw,
- the file `crash.txt` and the log, if the window failed ([where they are](docs/GUIDE.md#when-something-does-not-work)).
  Read the log before you send it, and take out what is private.

For a security fault see [SECURITY.md](SECURITY.md).

## More

- [docs/GUIDE.md](docs/GUIDE.md): using Xiu
- [docs/USAGE.md](docs/USAGE.md): all switches, commands and variables
- [docs/PROFILES.md](docs/PROFILES.md), [docs/PAGES.md](docs/PAGES.md): profiles and HTML pages in detail
- [docs/CAPABILITIES.md](docs/CAPABILITIES.md): what the terminal understands, for people who write programs for it
- [docs/PERF.md](docs/PERF.md), [docs/RELEASE.md](docs/RELEASE.md): measuring Xiu, making packages of it
- [CONTRIBUTING.md](CONTRIBUTING.md), [CHANGELOG.md](CHANGELOG.md)

## Licence

BSD 3-Clause, see [LICENSE](LICENSE). [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) has the notices of the libraries
that Xiu uses.
