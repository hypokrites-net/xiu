# Changes

## Unreleased

- For those who build Xiu: no test module written out inside a file stands before other code any more, which the Clippy of Rust 1.101 refuses.
- The row of tabs belongs to the window: it stays and works while the text is hidden, a page ends where it begins, and
  Xiu starts with the shell hidden (`λ`, the circle, `F13` or `` Ctrl+Shift+` `` bring it up; the setting `shell = "on"`
  starts with it). The console is tab 0 in commands, and the title of what is in front stands in the window's first line.
- In the settings a click or a tap on `‹` is one step less and on `›` one step more; before, every click was one more.
  The opacity stops at 30 % and at 100 % instead of going round, and an arrow that leads nowhere is drawn quiet. A click
  on the name or the value changes nothing any more. The panel keeps its width and its place while a value in it
  changes.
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
