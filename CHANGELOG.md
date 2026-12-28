# Changes

## Unreleased

- For those who build Xiu: no test module written out inside a file stands before other code any more, which the Clippy of Rust 1.101 refuses.
- Closing the window no longer asks about the programs in its tabs. The window goes at once; every tab gets `Ctrl+C`, up
  to three seconds for its programs to end, and then the close. The new setting **Ask before quitting while programs
  run** under **Sessions & Preferences** brings the question back. Closing one tab still asks when a program runs in it.
- When the system signs out or ends Xiu, tabs with WSL, SSH or a connected Telnet get their time after `Ctrl+C` too.
  Until now they were closed at once.
- A tab with the shell `zeta` at its prompt closes without a question: the helpers that `zeta` keeps ready are no longer
  taken for programs. A question that names several programs of one name says it once with the number, such as
  `cargo.exe (3)`.
- The version of Xiu stands at the right end of the window's first line.
- The row of tabs shows how busy the graphics card is that draws Xiu, as blue bars and in percent, in a block of its own
  beside that of the processors: the new plug-in `gpu`. The two blocks say `CPU` and `GPU`. A row whose plug-ins or colours you chose yourself stays as it is;
  `row set load gpu date time host` adds it.
- **Menu**, **View**, **Frames a second** shows in the first line, beside the title, how many frames Xiu draws and how long one takes; in Root
  it is `frames on`. Test versions start with it on. See [Frames a second](docs/GUIDE.md#frames-a-second).
- HTML pages scroll as far as in a browser at every notch of the wheel (100 pixels), moving the pointer over a page no
  longer makes it stand still, and a page is laid out in about half the time.
- HTML pages are drawn with the newest page renderer: long pages with many styles, which said "Cannot display this page", are
  shown whole and sooner, `text-fit` works, and lines break and hang punctuation as in a browser.
- Large pages scroll smoothly: a frame draws only what is near the window, so a page of 2.5 MB keeps up with a 4K screen.
  A notch of the wheel, `PgUp`, `PgDn`, `Space`, `Home` and `End` take the page to its new place along a short way; a
  touchpad moves it at once, and where the system asks for less motion it jumps.
- A page that is taller than the window has a scroll bar at the right edge, which you can drag. A click above or below its
  thumb goes a page. A page can hide the bar with `scrollbar-width: none`.
- Xiu shows a few websites itself, in a tab and without a browser: the hosts that you add to
  **Sites in Xiu** under **Sessions & Preferences**; every other web address still opens in your browser. The list begins
  empty. See [Sites in Xiu](docs/GUIDE.md#sites-in-xiu).
- The file explorer does more of what the Finder does, in every place it opens (this computer, SFTP, FTP, shares):
  groups under headings by kind, date or size; what is known of the chosen thing at the right (`Ctrl+I`); choices for
  each view (`Ctrl+J`); columns for the rights and the ending; new names for many files at once, undone with one
  `Ctrl+Z`; packing into a zip archive and unpacking one, without writing over anything; and searching by kind, ending,
  size and date, with searches that can be kept at the side. See [Folders](docs/GUIDE.md#folders).

- The file explorer opens shared folders of other computers: `smb://computer/share/folder` or `\\computer\share\folder`, the tile **Windows share** on the start page, and cards for connected shares. Your system does the connecting and asks for a password in its own window; on Linux the share must be mounted or opened in the desktop's file manager first. See [Shares of other computers](docs/GUIDE.md#shares-of-other-computers).
- The file explorer is finished more like the Finder: rows and icons light up under the pointer, an inactive
  window dims its selection, long names are shortened in the middle, and columns give way when a name has no room.
- The [Xiu skill for AI agents](skill/SKILL.md) explains the console, Root and tabs, with examples for every `xiu` command.
- A tab can show folders: of this computer (`file://`), over SSH (`sftp://`) and of FTP servers (`ftp://`, not secret). Files are
  copied, moved and dragged between them, with a question before anything is written over. See
  [Folders](docs/GUIDE.md#folders). An SSH tab leads to the files of its computer, and web addresses in it open now.
  On the start page Files, SFTP, SSHFS and FTP are tiles, and the card of a folder or a drive opens it in the tab; the
  shell there is in the card's menu, as the files of an SSH computer are in the menu of its card.
- The page of a new tab is a start page: one large line, a tile for each kind of session with a pop-up for its address,
  and cards for your profiles, WSL systems, SSH computers, drives and last sessions, found on this computer alone.
- Local pages with dense gradients draw faster at supported scales.
- Xiu no longer ends at the start with a see-through window on graphics drivers that keep a window to the kind it had
  first. The window begins with what it needs for that, and a driver that refuses it later makes it solid.
- An error of the graphics driver no longer closes the window with its tabs: Xiu starts its drawing again, up to six times
  in a row. Each failure leaves its time, version and place in the source in one small file, `crash.txt`, beside the
  profiles; the notice names it, no text from the tabs is in it, and Xiu sends it nowhere.
- `telnet://host` opens a Telnet session in a tab, without another program and with a sign that it is not secret.
- When the program of a tab ends, the line that says so stands below its text and no longer over the second row of it.
- A see-through window is see-through also behind a program that fills it with its own colour, such as a monitor with
  a theme. It was solid there. Cells in another colour stay solid, unless `opacity cells` is on.
- A new tab, and tab 1 of a new window, is a page on which you choose the session that this tab becomes: a name or an
  address, a profile, SSH, a website, WSL, a file, or one of the last ten sessions. `Enter` opens the default profile,
  and `new-tabs default` skips the page. `λ` puts the console away again, and a dot on it says that it printed something.
- The row of tabs belongs to the window: it stays and works while the text is hidden, a page ends where it begins, and
  Xiu starts with the shell hidden (`λ`, the circle, `F13` or `` Ctrl+Shift+` `` bring it up; the setting `shell = "on"`
  starts with it). The console is tab 0 in commands, and the title of what is in front stands in the window's first line.
- In the settings a click or a tap on `‹` is one step less and on `›` one step more; before, every click was one more.
  The opacity stops at 30 % and at 100 % instead of going round, and an arrow that leads nowhere is drawn quiet. A click
  on the name or the value changes nothing any more. The panel keeps its width and its place while a value in it
  changes.
- The console comes on like an old tube television the first time, too, once its shell has written something, and also
  over a page and back to it with `λ`, the circle and `` Ctrl+Shift+` ``.
- Menus, settings, questions, the search and the address line stay open when you go to another program, with the row and
  the text you were at. The click that brings the window back to the front does nothing else to them.
- A right click opens Xiu's menu also over a program that takes the mouse, such as `vim` or `mc`; with `Shift` it is the
  program's. **Right click** in the settings, or the new command `right-click program`, turns that round. The menu of
  the text ends in **Menu**, the menu of the window, and in Root a right click opens that one.
- A version has four numbers now, `MAJOR.MINOR.SUB.REVISION`, and a letter for an alpha: an odd third number is a build in
  development, an even one a release, and the fourth counts the builds. `1.0.1.8a` is one after 1.0.0a.
- The window has a console of its own, your shell without a tab: `λ` at the left of the row or `Ctrl+Alt+Home` goes
  there, and is red while it is in front. The row holds only the sessions you open, closing the last one leaves the
  window open, and Xiu's command line is under **Commands of Xiu** in the menu, `Ctrl+Shift+X` or `xiu root`.
- The ground of the window can be see-through, from 100 % (solid, as before) down to 30 %, with `Ctrl+Shift+PgUp` and
  `Ctrl+Shift+PgDn`, the new command `opacity`, the settings, or a value of a profile. Letters and menus keep their full
  strength, and hard-to-read text gets more ground under it. Windows 11 can blur what is behind.
- On Windows a tab keeps the name of the program that you started: what that program starts for itself for a moment,
  and the console host of Windows, no longer take its place.
- The circle at the top left turns the text on and off as an old tube television does, in under half a second: a dot,
  a line that is brighter where the text is denser, then the picture. Typing never waits for it. It is left out where
  the system asks for less motion, with `--no-animation`, and with `effect = "off"` among the window's settings.
- While the text comes on, its picture shakes a little, as a tube television's does while its circuits warm up: the dot
  trembles, the line swings past its length, and the rows waver before they stand still, each switch a little
  differently from the one before.
- The letters stay sharp while the picture opens and closes: those the font has outlines for are drawn from them at the
  size they have in that moment, not from resized pictures of letters. Emoji in colour, ligatures and combined letters
  are still resized pictures. Text that stands still looks as before.
- `F13`, `F14`, `F15` and `F16` press the four symbols at the top left of the window: hide or show the text, minimise,
  maximise, and close.
- Menus are pop-ups over the text: a submenu opens beside its row and lies on the menu it came from, and
  **Sessions & Preferences**, **Keyboard** and **Help** are panels over the text with a cross, while the tab under
  them goes on. `Esc` or the cross goes one step back, to the menu or the panel underneath, which stays drawn.
- The row of tabs looks like a status line with arrows. A tab is as wide as its number and its name, and the selected
  one stands on a block of its own.
- A tab is named by the program that runs in it now, such as `vim`, and by its shell again when that ends. A name that
  you gave it stays. The title that a program sets is the title of the window.
- A tab on another computer, over `ssh://` or with `ssh` or `mosh` running in it, has a colour of its own.
- At the right of the row stand small plug-ins: `load` with bars, `date`, `time` and `host`. `row set` chooses them and
  their order, `row colours` one of two sets of colours, `classic` and `vivid`. They give way when the tabs need the
  room.
- The new command `row`, also as `xiu row`.
- The row of tabs is the last line of the window, in place of the address bar, which now shows only while you type an
  address; `row at top` or the settings put the row back at the top.
- A setup for Windows: one file that installs, upgrades, repairs and uninstalls Xiu for your account with a double click,
  or with `/quiet` without a window. It can put a shortcut on the desktop and Xiu into your `PATH`. Release candidates get
  one, that is 1.1 and later with an even third number; [it is not signed](README.md#the-setup-for-windows).
- HTML pages look much more as in a browser: columns, grids, tables, vertical text and text from right to left follow the
  rules of CSS more closely, `clip-path` cuts boxes to a shape, and a click, a label or a menu in a bar that stays while
  the page scrolls works where you see it ([what pages can do](docs/PAGES.md#what-a-page-can-look-like)).

## 1.0.0a

The first public version, an alpha.

- A window for Windows and Linux, drawn with Vulkan or OpenGL, with up to 64 tabs.
- Tabs with the shell of your account, a program of your choice, WSL on Windows, or SSH.
- Profiles for what a tab starts, its folder, keyboard layout, colours, font, history and bell, with a settings page.
- History of up to 10,000 rows a tab, with search.
- Selecting, copying and pasting with mouse and keyboard, and a question before a risky paste.
- Links that open in the browser, or show a file in its folder.
- The whole window can be used with the keyboard.
- What programs know from xterm, with 24-bit colours, mouse reports, synchronised output and the kitty keyboard protocol
  ([list](docs/CAPABILITIES.md)).
- An icon, 修, its last stroke blue like a cursor. Windows shows it for both programs, in the taskbar and in the Start
  menu, and Linux desktops in the menu, the dock and the task switcher.
- The program `xiu` gives commands to an open window.
- Local HTML pages without scripts and without the network.
- Classic mode for computers without a usable graphics card.

It comes as source, without programs to download. The README lists the [known limits](README.md#known-limits).
