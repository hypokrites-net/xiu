# Using Xiu

This guide is for somebody who has just built Xiu ([how](../README.md#building)). It has these parts:

- [First start](#first-start)
- [The console](#the-console)
- [Tabs](#tabs)
- [Root, Xiu's own command line](#root-xius-own-command-line)
- [Profiles](#profiles)
- [The keyboard](#the-keyboard)
- [The mouse](#the-mouse)
- [Copy and paste](#copy-and-paste)
- [Links](#links)
- [Search and history](#search-and-history)
- [HTML pages](#html-pages)
- [Folders](#folders)
- [SSH](#ssh)
- [Telnet](#telnet)
- [The program xiu](#the-program-xiu)
- [Where the settings are](#where-the-settings-are)
- [What a tab inherits](#what-a-tab-inherits)
- [Starting Xiu with options](#starting-xiu-with-options)
- [When something does not work](#when-something-does-not-work)

## First start

Start `liminal-xiu`. A window opens with [the row of tabs](#the-row-of-tabs) as its last line, and tab 1 is
[the page of a new tab](#the-page-of-a-new-tab). Press `Enter`, and this tab is your shell: Windows PowerShell on
Windows, the shell of your account on Linux. Or choose something else on the page.

Behind it the window has a shell of its own, [the console](#the-console). It is hidden: click the `λ` at the left of the
row or the circle at the top left, or press `` Ctrl+Shift+` `` or `F13`, and it comes up. The same puts it away again.

If you want the shell on from the start, [set it so](#where-the-settings-are). It is also on where a
[profile](#profiles) is set to open with the window, which then is tab 1, and with `--page` tab 1 is that page.

At the top left are four symbols and a word. Each symbol has a key, if your keyboard has it:

| Symbol | Key | What it does |
| --- | --- | --- |
| Circle | `F13` | Hides the text, and shows it again. Red while the text is shown, grey while it is hidden |
| Green triangle | `F14` | Minimises the window |
| Blue square | `F15` | Maximises the window, or makes it small again |
| Yellow X | `F16` | Closes the window |
| **Menu** | | New tab, settings, help and more |

In the middle of that line stands the title of what is in front: the one that its program sets, or the name of the tab,
or the title of a [page](#html-pages). A narrow window leaves it out. The last text at the right says which Xiu it is; what
`xiu version` says is the same.

While the text is hidden, nothing you type reaches the shell. The programs go on, and the row of tabs stays: a click on
a tab or on `λ`, or a key that chooses one, brings the text back with it.

The text comes on and goes off as an old tube television does, in under half a second: a bright dot in the middle, a
thin line that is brighter where the text is denser, then the picture opening to its full size, its letters sharp at
every height (emoji and ligatures are a little softer until it is open). Off is the same backwards. You can type from
the moment you switch it on, and you can switch again half-way.

While it comes on, the picture is not quite steady, as in a set whose circuits are still warming up: the dot trembles,
the line swings a little past its length and back, the picture is a touch too large and too dark at first, and its
rows waver sideways for a moment, so its edges are ragged. Then it stands still, and what you see is the text exactly
as it is. Going off, the picture loosens again, and the dot drifts a little before it goes out. All of this is small:
the dot moves by less than a hundredth of the window's height, a row by less than a hundredth and a half of its width.
Each switch since Xiu was started shakes a little differently from the ones before it.

With `λ`, the circle and its keys the console comes on over a [page](#html-pages) and goes off over it in the same way,
and `Ctrl+Alt+Home` brings it like that. The first time it waits up to a second for the first text of the shell, which
starts then. Another tab, or a session that you choose on the page, is there at once.

Xiu leaves the effect out, and the shaking with it, where the system asks for less motion (the animation setting of
Windows, the desktop's setting on Linux), with `--no-animation`, and when you
[turn it off](#where-the-settings-are).

Drag the strip at the top to move the window, and double-click it to maximise. Drag an edge or a corner to change the
size. The last line of the window is [the row of tabs](#the-row-of-tabs).

### A see-through window

The black ground of the window can let through what is behind it: the desktop and other windows. `Ctrl+Shift+PgDn` makes
it 5 % weaker, `Ctrl+Shift+PgUp` 5 % stronger, and a line beside the row of tabs shows the new value for a moment. 100 %
is solid, as Xiu comes, and 30 % is the least.

The same is under **Menu**, **Sessions & Preferences**, **See-through**. There a click on `‹` or the left arrow key makes
the ground 5 % weaker, a click on `›` or the right arrow key 5 % stronger. Both stop at the ends, 30 % and 100 %, where
the arrow that leads no further is drawn quiet. The second row is the value of the profile alone; one step above its
100 % it is **Window**, which follows the window. In Root:

| Command | What it does |
| --- | --- |
| `opacity` | shows what is set, and why the window stays solid if it does |
| `opacity 80` | the ground at 80 % |
| `opacity cells on` | lets cells through too to which a program gave a colour of its own. They stay solid otherwise, except where that is the colour the program gave the whole window |
| `opacity blur on` | blurs what is behind the window, on Windows 11 from version 22H2 on |
| `profile set work opacity 70` | a value of its own for the tabs of a profile; `-` follows the window again |

Only the ground gets weaker. Letters, the cursor, selected text, menus, questions, the row of tabs and HTML pages stay as
they are. Under letters that would be hard to read on a light or a dark background, and beside the cursor, Xiu lays as
much more ground as they need, so the weaker the ground, the more you see such plates behind the text.

The window stays solid, whatever is set, under high contrast, and on Windows while **Transparency effects** are off in
the settings of the system. It also does where the graphics driver cannot do it. Then it may work with the other way of
drawing: start Xiu with [`LIMINAL_XIU_BACKEND=gl`](#starting-xiu-with-options). On Linux with X11 it needs a compositing
manager. If neither the window nor any profile was see-through when Xiu started, it begins there with the next start. On
Wayland nothing more is needed. Windows may show a plain colour in place of the blur while another window has the keys.
Xiu has no blur on Linux; some desktops can blur windows themselves.

### Frames a second

**Menu**, **View**, **Frames a second** shows two numbers at the right in the window's first line, before the version, such as
`60 fps  4.1 ms`. The same choice again takes them away; a check mark in the menu says that they are on. In Root it is
`frames on` and `frames off`. A test version of Xiu, whose number ends in `a` or `b`, starts with them; a release starts
without them. Once you choose, your choice is kept.

- The first number is how many frames the window showed in the last second. Xiu draws only when something changes, so a
  small number is no sign of a slow one: a blinking cursor alone makes one or two. With fewer than three, it says
  `idle`. Until the numbers have been on for a second, it is `--`.
- The second is how long one of these frames took to make, in milliseconds: the median, so half of them took less and half
  took more. It is the work of Xiu from the start of a frame until the finished frame is given to the system. The wait
  for the screen is not in it, nor is what the graphics card does with the frame after that.

The numbers change at most twice a second, so that they can be read. To bring them down to `idle`, Xiu draws up to two
frames a second more, which are not counted. The search field covers them while it is open, and a window too small for
the numbers does not show them.

## The console

Every window has one terminal of its own, the console. It runs the shell of your default profile, starts when you first
show it and stays as long as the window. It has no tab, and `Ctrl+Shift+W` does not close it. In commands it is number 0:
`tab 0` goes there. If you want several shells in it, run `tmux` or the like there.

**Go to the console** with a click on `λ` at the left of [the row of tabs](#the-row-of-tabs), with `Ctrl+Alt+Home`, or
with `Ctrl+Tab` past the first or the last tab. There is no `Ctrl+0` for it: that key puts the text back to its size.
While the console is in front and its text is shown, the `λ` is bold on a red ground. Its state shows
when the mouse rests on `λ`, and a right click shows its address too.

**Put the console away** with another click on `λ`, with the circle, `` Ctrl+Shift+` `` or `F13`. The tab that was in
front before comes back, and what runs in the console goes on. A dot on `λ` says that it has printed something since.

**When its shell ends**, the console says so, and `Enter` starts it again.

If your default profile is no shell on this computer, such as an `ssh://` or `telnet://` address, the console runs the
shell of your account with the colours and the font of that profile.

## Tabs

A tab is a session that you started or connected to: a shell, a program, WSL or another computer. It can also be an
[HTML page](#html-pages).

**Open a tab** with `Ctrl+Shift+T`, a click on `+` in the row of tabs, or **New tab…** in a menu. It is called `New` and
shows a page on which you choose what it becomes. `Enter` on the empty line opens your default profile.

### The page of a new tab

Xiu draws this page itself. It needs no browser and no network. From the top it has:

- **A line for a name or an address.** The keyboard is in it at once. Below it stand the names and addresses that fit what
  you type: `Up` and `Down` go through them, `Enter` opens what is in the line, and a click opens a row.
- **A tile for each kind of session**: Shell, [SSH](#ssh), [Telnet](#telnet), Files, SFTP, SSHFS, FTP, Windows share, Website, on Windows
  Linux (WSL) if you have one, and Page or file. A tile opens a pop-up. On top it has the places of this kind that Xiu knows; a click or
  `Enter` opens one, and **Change** lets you alter it first. Below are the parts of an address, such as user, computer and
  port, and one line with the whole address: type into either, or paste, and the other follows. `Esc` or a click beside it
  closes the pop-up, and what you typed is there when you open it again. SSH and Linux ask for a password only later, in
  the tab. Telnet hides nothing on the way. **Files** opens a [folder](#folders) or a drive of this computer in the tab,
  and with nothing typed all its drives. **SFTP** and **FTP** open the folders of another computer; **SSHFS** does what
  SFTP does and then attaches the folder to this computer. SFTP and SSHFS also list the computers in your OpenSSH
  configuration, and FTP hides nothing on the way. **Windows share** asks for the computer, the share and the folder, and
  opens a [shared folder](#shares-of-other-computers) as your system reaches it; with the computer alone you get the list
  of its shares. **Page or file** takes the whole path of a file or a folder: an HTML file is
  shown [as a page](#html-pages), a folder [in the tab](#folders), and any other file in its folder.
- **A card for each place**: your last ten sessions first, then your profiles, WSL distributions, the computers in your
  OpenSSH configuration, your home folder, your drives and the shares that this computer is connected to. Each place has
  one card, and so has each profile. A click or
  `Enter` opens it; a folder or a drive opens [in the tab](#folders). A folder whose path an address cannot hold, one on
  a network share or with `%`, `#` or `?` in it, opens your default shell there instead, and its card says so. There are twelve at most, then **Show all**. While
  the keyboard is in the empty line, the keys `1` to `9` open the profile whose card has that number.
- **The menu of a card**, with `⋯`, a right click or `Shift+F10`: open it in another tab, change it or its profile, or take
  it off this page. For a folder it also has **Open a shell here**, and for a computer of SSH **Open its files**. **Show what was taken off this page** brings all of them back.
- **Clear the list of last sessions** forgets them.
- **Always open the default profile**: new tabs skip this page from then on, and so does a new window. To undo it, set
  **New tabs** under **Sessions & Preferences** to **Session options**, or type `new-tabs page` in Root.

`Tab` goes from one part of the page to the next, the arrows go through tiles and cards, and letters go to the line from
wherever you are. In a pop-up `Up` and `Down` go through the places, and `Right` goes to **Change**.

What you choose opens in this same tab, at its place in the row. `Esc` closes the page and goes back to where you were.
When you close the last tab, a new one with this page takes its place, and that one stays.

To find places Xiu asks no other computer, and starts nothing but the list of your WSL distributions. It does not look
around the network for shares: a share has a card when your system is connected to it now, or when you opened it before. In the folder `.ssh`
it reads `config` and the files in that folder that `config` includes, and of them only `Host`, `HostName`, `User`,
`Port` and `Include`. It opens no keys, so for an `Include` with `*` or `?` right in `.ssh` it takes only files with `conf`
in their name. A `Host` with `*` or `?` in it is no single computer and has no card.

You can type these into the line:

| You type | You get |
| --- | --- |
| the name of a profile | that profile |
| `shell://` | your shell |
| `wsl://` | your default WSL distribution (Windows only) |
| `WSL: Debian` or `WSL: user@Debian` | the distribution of this name (Windows only) |
| `Folder: /home/me/src` or `Folder: C:\src` | your default shell in this folder |
| `ssh://user@host` or `ssh://user@host:2222` | another computer over [SSH](#ssh) |
| `telnet://host` or `telnet://host:2323` | another computer or a device over [Telnet](#telnet), which is not secret |
| `demo.example.org` or `https://demo.example.org/page.html` | the [site in this tab](#sites-in-xiu), if its host is in the list **Sites in Xiu** |
| `https://example.org` | the page in your browser |
| `file://`, or the path of a folder | the drives, or that [folder](#folders), in the tab |
| `sftp://user@host` or `sftp://user@host:2222/srv` | a [folder](#folders) of another computer, over SSH. `sshfs://` means the same |
| `ftp://host` or `ftp://user@host:2121/pub` | a [folder](#folders) of an FTP server, which is not secret |
| `smb://computer/share/folder` or `\\computer\share\folder` | a [shared folder](#shares-of-other-computers) of another computer. `smb://computer` lists its shares |
| `file:///home/me/a.txt` or `file:///C:/folder/a.txt` | the file shown in its folder; it is not opened. Write the path with `/`; `%`, `#` and `?` are not allowed in it |
| the whole path of a file, as `/home/me/a.txt` or `C:\folder\a.txt` | the same |
| the path of an `.html`, `.htm` or `.xhtml` file | after a question the file as a [page](#html-pages) in this tab |

Of the last sessions Xiu keeps where they went and nothing more: the name of the profile or of the distribution, the
address, the path of a page or a folder. It keeps no arguments and no passwords, and of a website only its host, whether
it opened in your browser or in Xiu. Tabs that
`xiu` opened are not in the list. To keep none, turn off **Last sessions** under **Sessions & Preferences** or type
`recent off` in Root; this also forgets those that were kept. Which cards you took off the page is kept beside them, until
you bring them back.

### Working with tabs

A window holds up to 64 tabs. A new tab starts in the folder of its profile, or in your home folder, not in the folder
of the tab you were in.

**Change tabs** with a click, with `Ctrl+Tab`, or with `Ctrl+1` to `Ctrl+9`. The first tab is number 1. The `λ` at the
left is no tab: it goes to [the console](#the-console).

**Rename a tab** with a right click on it and **Rename…**. Without the mouse press `Ctrl+Shift+F6`, move to the tab with
`Tab`, then press `F2` and type the name. Or type `tab rename 2 build` in Root.

**Close a tab** with `Ctrl+Shift+W`, a middle click on it, its menu, or by leaving the shell. A shell that only waits for you
closes at once. If a program still runs, Xiu asks:

- **Interrupt and close** sends `Ctrl+C` and waits up to ten seconds for the program to end.
- **Close now** closes the tab as if the window went away. A program that stays can then be ended by force, after a
  second question.
- **Cancel** leaves everything as it is.

Tabs with WSL or SSH, and Telnet tabs that are connected, always ask, because Xiu cannot see what runs there. If you
leave the shell on Windows while programs that it started still run, Xiu names them and asks whether to close them too.
Several programs of one name are said once with their number, such as `cargo.exe (3)`. The helpers that `zeta` keeps
ready at its prompt belong to the shell, and Xiu does not ask about them.

**Closing the window asks nothing.** The window goes at once. Every tab and the console get `Ctrl+C`, up to three seconds
for their programs to end, and then the close, as when you sign out of Windows. If you want to be asked, switch on
**Ask before quitting while programs run** under **Sessions & Preferences**: Xiu then goes through the tabs one by one
with the questions above, and asks for the console last.

**When a program ends or cannot start**, the tab stays and says so. `Enter` starts it again.

### The row of tabs

The row shows `λ` at the left, the button of [the console](#the-console), then each tab with its number and its name. The
number is the one of `Ctrl+1` to `Ctrl+9`. The selected tab stands on a block of its own colour; while the console is in
front, the ground of `λ` is red and no tab is selected. A dot on `λ` says that [the console](#the-console) has printed
something while it was put away. `+` behind the last tab opens a new one.

**The row belongs to the window, not to the text.** It stays when you hide the text, goes on showing names, load and
time, and works as before: a tab or `λ` that you choose is shown at once, and you can open, rename and close tabs.

**The row is the last line of the window.** If you want it below the strip at the top, choose `top` for **Row of tabs**
under **Sessions & Preferences**, or type `row at top` in Root. `row at bottom` brings it back. Xiu keeps the choice.

**The address of a tab and its state** show when the mouse rests on it, or when you go to it with `Ctrl+Shift+F6` and
`Tab`. They also head the menu of the tab, which a right click opens, or `Shift+F10` on the tab, or a finger on the tab
that is already selected. A tab that does not simply run has a sign and a word for it behind its name. In a narrow row
only the sign stays:

| Sign | The tab |
| --- | --- |
| `■` | has ended |
| `…` | is still connecting |
| `?` | asks you something |
| `!` | could not start, or something else is wrong |
| `!` with `not secret` | is a [Telnet](#telnet) or an [FTP](#folders) tab: others can read it on the way. This sign stays, whatever else the tab says. With short names it is a `!` behind the number |

What the window has to tell you, such as a command that failed or where a link leads, stands on a line of its own beside
the row, over the text, and goes again.

**A tab is named by the program that runs in it now**, such as `bash`, `powershell`, `vim` or `htop`, and by its shell
again when that program ends. Xiu looks once a second. A name that you gave the tab stays. Xiu cannot see into WSL or
into another computer: a WSL tab has the name of its profile, an `ssh://` tab the `user@host` of its address, and a
`telnet://` tab the host. The title that a program sets is the title of the window, and stands in the middle of its
first line.

On Linux that program is the one that has the terminal. Windows does not say which one has it. There Xiu names `ssh`,
`mosh` or `mosh-client` if the tab started one, otherwise the last program that the tab started and that is not a
shell. So a program that uses `ssh` itself, as `git fetch` can, is shown as `ssh` while that runs.

**A tab on another computer has a colour that nothing else in the row has**, purple or, in the vivid colours, magenta.
That is an `ssh://` or `telnet://` tab, and any other tab while `ssh`, `mosh` or `mosh-client` runs in it. A name that
you gave such a tab has the word `remote` before it.

**At the right stand small plug-ins**, as Xiu comes `load gpu date time host`:

| Plug-in | What it shows |
| --- | --- |
| `load` | `CPU`, then bars for how busy the processors were at its last 16 looks, one every five seconds, then that share in percent and three numbers for the last 1, 5 and 15 minutes |
| `gpu` | `GPU`, on a ground of its own: the same bars and the share in percent for the graphics card that draws Xiu |
| `date`, `time` | the day and the local time |
| `host` | the name of this computer. While an `ssh://` or `telnet://` tab is selected, the name of the other one, in the colour of that tab |

On Linux the three numbers are the system's own load. Windows keeps none: there they are the number of busy
processors, which Xiu averages from the system's time counters every five seconds since the row was first shown. They
are not looked at while the window is hidden or minimised. The load is green, yellow from 70 % of the processors and red
from all of them. The bars, and on Windows the numbers, cannot pass 100 % and are red from 95 %.

**`gpu` is about one card**, the one that draws Xiu, also in a computer with two. On Windows its busiest part counts, as
in the Task Manager: a card that only plays a video is as busy as its video decoder. On Linux it is the load that the
driver tells, and not every driver counts the video decoder in it. The bars are blue, yellow from 70 % and red from 95 %. Rest the mouse on
the plot, and a line names the card, its load and how much of that is Xiu's own. When Xiu goes to another card, the plot
goes with it and starts anew.

Where the system does not say how busy that card is, there is no plot, and the line of `load` says so when the mouse
rests there. That is so in WSL, and while Xiu draws with OpenGL. On Linux the figure comes from the driver, for NVIDIA
from the library `libnvidia-ml` that its driver brings. The drivers for Intel only count for each program, so Xiu adds
up your own programs. With many of them open the plot begins a few looks later, when all have been searched, and what
another account runs is not in it.

A row that you chose yourself, or whose colours you did, stays as it is: `row set load gpu date time host` puts `gpu`
into it.

In Root, `row` shows what is set. `row set time host` chooses the plug-ins and their order, `row set none` takes them
away, and `row colours vivid` or `row colours classic` chooses the colours of the row. Under high contrast the row is
black, white and grey.

When the row is too narrow for everything, the tabs come first. At the right the bars of `gpu` go, then its name and percent. Of
`load` the three numbers go next, then the bars and the percent, and then the date, the time and the host. After that the
names of the tabs get shorter, and at last the row shows only the tabs around the selected one.

## Root, Xiu's own command line

Choose **Commands of Xiu** under **Menu** or in the menu of `λ`, press `Ctrl+Shift+X`, or type `xiu root` in a shell of
the window. `Ctrl+Shift+X` again goes back to where you were. Root is not a shell. It takes commands for Xiu itself;
`help` lists them, and `Tab` completes them. `Up` and `Down` bring back earlier lines, `PgUp` and `PgDn` scroll. Lines
that you paste into Root are run.

You can give the commands of the first table without going to Root: write `xiu` in front of them in the console or in a
tab, as in `xiu row at top`.

| Command | What it does |
| --- | --- |
| `help`, `help tab` | lists the commands, or explains one |
| `console`, `root` | goes to [the console](#the-console), to Root |
| `tab` or `tab list` | lists the console as 0, then the tabs from 1. Also `tab 0`, `tab 2`, `tab next`, `tab prev`, `tab new`, `tab new shell://`, `tab close 2`, `tab rename 2 build` |
| `open ssh://me@server` | opens an address in a new tab |
| `profile` | shows and changes [profiles](#profiles) |
| `scheme list`, `scheme set ball`, `scheme set none` | the moving picture behind the text: `ball`, `mystify` or none |
| `mystify on`, `mystify off` | starts and stops its movement |
| `row`, `row set time host`, `row set none`, `row colours vivid`, `row at top` | the right side, the colours and the place of [the row of tabs](#the-row-of-tabs) |
| `opacity 80`, `opacity cells on`, `opacity blur on` | how [see-through](#a-see-through-window) the window is |
| `right-click menu`, `right-click program` | what a [right click](#the-mouse) does over a program that takes the mouse |
| `new-tabs page`, `new-tabs default` | whether a new tab is [the page to choose on](#the-page-of-a-new-tab) or the default profile at once |
| `recent on`, `recent off`, `recent clear` | keeps the last sessions for that page, or not, or forgets them |
| `frames on`, `frames off` | shows the [frames a second](#frames-a-second) in the first line |
| `times on`, `times off` | shows at each row when it arrived |
| `overlay on`, `overlay off`, `overlay toggle` | shows and hides the text |
| `title TEXT` | sets the title until a program changes it |
| `scene reset` | puts a turned text flat again |
| `backend` | says what draws the window |
| `version` | the version of Xiu |

These work in Root only. Where one takes the number of a tab, `0` or `console` in its place means the console, as in
`copy 0`:

| Command | What it does |
| --- | --- |
| `preferences`, `keyboard`, `new-tab` | open the settings, the keyboard page, a new tab |
| `keymap list`, `keymap set german`, `keymap test german` | Root's keyboard layout |
| `keyscan` | shows what each key sends |
| `copy 2`, `paste 2`, `select-all 2`, `mark 2`, `find 2` | the same as the keys, for tab 2 |
| `scroll 2 page-up` | also `up`, `down`, `page-down`, `top`, `bottom` |
| `zoom 2 in` | also `out`, `reset` |
| `clear-tab 2` | empties the screen and the history of tab 2 |
| `osc52 2 on`, `osc52 2 off` | lets programs in tab 2 write to the clipboard, or not |
| `open-link 2 ADDRESS`, `reveal-link 2 ADDRESS` | opens a link of tab 2, or shows a file in its folder |
| `clear`, `echo`, `whoami` | small helpers |
| `exit` | closes the window |

## Profiles

A profile is a named set of settings for a tab. There is one at the start, `default`. Change it under **Menu**, then
**Sessions & Preferences**. The arrows move, `Enter` changes a setting, and `Esc` goes back. In the first row the left
and right arrows change the profile, and `Enter` opens the page for font and size.

A value between `‹` and `›` is changed by these: a click or a tap on `‹` goes one back, on `›` one on, as the left and
right arrow keys do in that row. A click on the name or the value itself only chooses the row; in the first row,
**Profile**, it opens the page for font and size, as `Enter` does.

The same works in Root. In the console or a tab, write `xiu` in front, and quotes around a value of several words, as in
`xiu profile set work font "DejaVu Sans Mono"`:

```text
profile list
profile new work
profile set work scheme amber
profile set work size 18
profile show work
profile delete work
```

| Setting | Values | At the start |
| --- | --- | --- |
| `name` | up to 64 letters, digits, `.`, `-` and `_` | `default` |
| `url` | what the tab opens: `shell://`, `wsl://`, `ssh://...`, `telnet://...` and the other [addresses](#tabs) | `shell://` |
| `program` | the program that a `shell://` tab starts: its full path, or a name that is found in `PATH` | your shell |
| `args` | up to 32 words given to that program, see below | none |
| `folder` | the folder to start in | your home folder |
| `layout` | `system`, `us`, `us-international`, `uk`, `german`, `french`, `dvorak`, `colemak` | `system` |
| `scheme` | the colours `amber` or `ice`, or the moving pictures `ball` or `mystify` | light grey on black |
| `scrollback` | rows of history, `0` to `10000` | `10000` |
| `bell` | `on` or `off` | `on` |
| `font` | the name of an installed font | chosen by Xiu |
| `size` | `8` to `64` | `16` |
| `line-height` | `100` to `200` per cent, or `1.00` to `2.00` | `130` |
| `letter-spacing` | `0` to `16` | `0` |
| `padding` | `0` to `64`, the space around the text | `6` |
| `opacity` | `30` to `100` per cent, how [solid](#a-see-through-window) the window is while such a tab is in front | as the window |
| `default` | `on` makes this the profile for new tabs, and from the next start for [the console](#the-console) | |
| `startup` | the profiles that open in tabs with the window, in front of the console, such as `work,work,default`. There is one such list, whichever profile you name | none: tab 1 is [the page of a new tab](#the-page-of-a-new-tab) |

`-` as the value empties `program`, `args`, `folder`, `scheme`, `font`, `size`, `opacity` and `startup`. For the others
give the value you want.

Font, size, line height, letter spacing, padding and opacity change open tabs at once. The rest holds for new tabs. There can be
64 profiles. One that is the default or opens at the start cannot be deleted.

### Another shell or program

**Program** on the settings page offers what it finds on your computer: on Windows PowerShell 7, Windows PowerShell,
Command Prompt, the WSL distributions and Git Bash, on Linux your login shell and those in `/etc/shells`, and on both
`zeta`, a shell like zsh. Any other program goes by its name or path:

```text
profile new seven
profile set seven program pwsh
```

Then open a tab with `Ctrl+Shift+T`, `seven` and `Enter`.

If the program is missing or cannot start, the tab says so with its name.

Before you close a tab with a program that is not a shell, Xiu asks, because it cannot know whether the program only
waits.

When a command from a tab, such as `xiu profile set`, or a line that you paste into Root would change what a profile
starts, the window shows the whole new command and asks you first. `Enter` alone means no, and a yes counts only after
the question has been there for a second. After a no, `xiu` cannot make the window ask again for a minute. A program can
therefore not put itself into a profile through Xiu without your knowledge. Like your shell's startup files,
`profiles.txt` itself can be changed by any program that runs as you. There is
[more about this](PROFILES.md#who-may-change-what-starts), and about
[how a program is found](PROFILES.md#a-program-of-your-own).

### Words for the program

Separate words with spaces. Put double quotes around a word with spaces, and write `""` for a quote inside. The program
gets the words as they are; no shell reads them:

```text
profile set work program fish
profile set work args -C "cd 'my project'"
```

`cmd.exe` and batch files are special: a word with `"`, `%`, `!`, `^`, `&`, `|`, `<` or `>` is refused, because they would
read it in their own way.

Without a `program`, `args` takes only these: for your shell `-NoLogo`, `-NoProfile`, `-NoExit`, `-i`, `-l`, `--login`,
`--norc` and `--noprofile`; for WSL `-d NAME` for the distribution and `-u NAME` for the user; for SSH `-4` or `-6`,
and `-C`; for Telnet [its choices](#telnet). For example, on Windows:

```text
profile new ubuntu wsl://
profile set ubuntu args -d Ubuntu
```

## The keyboard

The shortcuts cannot be changed. Letters go by your keyboard layout. If it has no Latin letters, the key at the usual
place counts.

### Tabs and window

| Keys | What they do |
| --- | --- |
| `Ctrl+Shift+T` | open [a new tab](#the-page-of-a-new-tab); then `Enter` for the default profile |
| `Ctrl+Shift+W` | close the tab |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | next and previous tab; past the last and the first one the console |
| `Ctrl+1` to `Ctrl+9` | tab 1 to 9 |
| `Ctrl+Alt+Home` | [the console](#the-console) |
| `Ctrl+Shift+X` | [Root](#root-xius-own-command-line), and back |
| `` Ctrl+Shift+` `` | hide or show the text. It is the key left of `1` |
| `Ctrl+Shift+F6` | [use the window without the mouse](#the-window-without-the-mouse) |
| `F13`, `F14`, `F15`, `F16` | the four [symbols at the top left](#first-start): hide or show the text, minimise, maximise, close the window |
| `Ctrl+=`, `Ctrl+-`, `Ctrl+0` | text larger, smaller, as in the profile |
| `Ctrl+Shift+0` | put text that was turned with the mouse flat again |
| `Ctrl+Shift+PgUp`, `Ctrl+Shift+PgDn` | the window more solid, more [see-through](#a-see-through-window) |

`F13` to `F16` do what a click on their symbol does. They count only when pressed alone, and a key that is held down
counts once. While a menu, a question or the settings are open, they do nothing.

Xiu goes by the name that your keyboard layout gives a key. The usual layouts of Linux call these four keys `XF86Tools`
and `XF86Launch5` to `XF86Launch7`; there the keys at the place of `F13` to `F16` count. If your desktop uses such a key
itself, Xiu does not get it.

### Text

| Keys | What they do |
| --- | --- |
| `Ctrl+Shift+C`, `Ctrl+Insert` | copy the selected text |
| `Ctrl+C` | on Windows copies if text is selected; otherwise it interrupts the program, as on Linux |
| `Ctrl+Shift+V`, `Shift+Insert` | paste |
| `Ctrl+V` | on Windows pastes; on Linux it goes to the program |
| `Ctrl+Shift+M` | [select with the keyboard](#selecting-with-the-keyboard) |
| `Ctrl+Shift+F` | search |
| `Shift+PgUp`, `Shift+PgDn` | one page up or down in the history |
| `Ctrl+Shift+Up`, `Ctrl+Shift+Down` | one row up or down |
| `Ctrl+Shift+Home`, `Ctrl+Shift+End` | the oldest row, the newest row |
| `Shift+F10`, menu key | the menu of a right click |

A program that fills the screen, such as `vim` or `less`, gets the keys of the last four lines itself. The other
shortcuts stay with Xiu. A program can ask for the whole keyboard; the window asks you, and if you allow it, that
program gets every key until it lets go.

### The window without the mouse

`Ctrl+Shift+F6` marks the first button at the top left.

| Keys | What they do |
| --- | --- |
| `Tab`, `Shift+Tab` | go through the buttons, an open search, `λ`, the tabs with their crosses, and `+`; while a line for a name is open in the row, through the buttons and that line |
| arrows, `Home`, `End`, `PgUp`, `PgDn` | move among the buttons, or among the tabs |
| `Enter`, `Space` | press what is marked |
| `F2` on a tab | rename it |
| `Delete` on a tab | close it |
| `Shift+F10`, menu key on a tab | its menu |
| `Esc` | back to the terminal |

### Menus, questions and settings

| Keys | What they do |
| --- | --- |
| arrows, `Tab`, `Shift+Tab` | move |
| `Home`, `End`, `PgUp`, `PgDn` | first and last row, a page up or down |
| a letter | the next row that begins with it |
| `Enter`, `Space` | choose |
| `Right`, `Left` | into a submenu and out of it |
| `Esc` | one step back |

A menu opens over the text, which stays visible around it and goes on running. A row with a small arrow `›` opens a
submenu beside it. The submenu lies a little on the menu it came from, and that menu stays, greyed, with the row that
led on marked, so you see the whole way. **Sessions & Preferences** and **Help** open as panels over the text, with a
cross `×` at the top right. So does **Keyboard**, the chart of the layout with the key scanner: opened from the
settings, it lies on them. What a panel was opened from stays under it, greyed, at its place.

`Esc` or the cross always goes exactly one step back, however a panel was opened: from **Keyboard** to the settings,
from the settings or **Help** to the menu they were opened from, from the menu to the text. A panel that a command or a
key shortcut opened, with no menu before it, goes back to the text. A click beside everything closes all of it at once.

A click into another program or `Alt+Tab` closes nothing: menus, settings, questions, the search and the line for a name
are there when you come back, on the same row and with what you typed. The click that brings the window to the front
does nothing else to them; the next one counts. Only the symbols that minimise, maximise and close, the strip and the
edges of the window take the first click too. Close what is open before you drop a file on a tab. A question whether a
program may have the keys still ends after half a minute.

Where the window is too small for a panel, the panel takes the room there is and its lines scroll. The page that
`xiu menu` shows in Root is text in the terminal, and stays so.

Where Xiu asks whether to paste several lines, to open a page or a web address, to trust a computer, to allow a program
something or to let a profile start something else, `Enter` alone means no.

### Writing in the name of a tab, the search and Root

| Keys | What they do |
| --- | --- |
| `Left`, `Right`, `Home`, `End` | move |
| `Ctrl+Left`, `Ctrl+Right` | move by a word |
| the same with `Shift` | select |
| `Ctrl+A` | select all |
| `Backspace`, `Delete` | delete a letter, with `Ctrl` a word |
| the keys for paste | paste |
| `Tab`, `Shift+Tab` | leave the name or the search for the rest of the window; in Root `Tab` completes |

### Selecting with the keyboard

`Ctrl+Shift+M` puts a mark into the text.

| Keys | What they do |
| --- | --- |
| arrows, `Home`, `End`, `PgUp`, `PgDn` | move the mark |
| `Ctrl+Left`, `Ctrl+Right` | by a word |
| the same with `Shift` | select |
| `Alt` | select a rectangle, or lines again |
| `Enter` | copy and leave |
| `Shift+F10`, menu key | the menu, with the link under the mark |
| `Esc` | leave |

## The mouse

| You do | It does |
| --- | --- |
| drag | select text; past the upper or lower edge the history scrolls along |
| double click, triple click | select a word, a line |
| `Alt` and drag | select a rectangle |
| `Shift` and click | extend the selection |
| right click | menu: copy, paste, select all, find, row times, clear, what fits the link under the mouse, and **Menu**, the menu of the window; in Root the menu of the window at once |
| `Shift` and right click | gives the click to a program that takes the mouse |
| right click a tab in the row | its menu: address and state, rename, close, new tab |
| rest on a tab in the row | shows its address and its state |
| rest on a menu row with `›` | its submenu opens after a moment; a click opens it at once |
| click a row of a menu further back | back to that menu, and what the row says |
| click beside the menus and panels | closes them all; the click does not reach the program |
| click a menu or a panel under the topmost panel | one step back, as `Esc` |
| wheel over a menu or a panel | moves that one only |
| middle click in the text | on Linux paste what was selected last |
| wheel | scroll three rows |
| `Ctrl` and click | open a link |
| `Ctrl` and wheel, `Ctrl` and drag | bring the text nearer, and turn it in space; `Ctrl+Shift+0` puts it flat again |

Some programs take the mouse for themselves, such as `vim` or `mc`. Hold `Shift` to select or scroll all the same. The
right click stays Xiu's: it opens the menu there too, and the program hears nothing of it. With `Shift` the program has
it. To turn that round, set **Right click** under **Sessions & Preferences** to **To the program**, or give the command
`right-click program`: then a right click goes to the program, and `Shift` and right click opens the menu.

## Copy and paste

Copied lines that only wrapped at the edge of the window stay one line.

Xiu asks before it pastes several lines into a program that would run each at once. If a program in a tab put the lines
on the clipboard during the last ten minutes, it asks in any case. Control characters are taken out. More than 1 MiB is
refused.

If you drop files on a tab, their names are written, quoted for the shell, without `Enter`. For one HTML file Xiu asks
whether you want its name or the page. On a tab with a [folder](#folders) they are copied into it.

Programs in a tab cannot read the clipboard. They can write to it only after you choose **Allow OSC 52 clipboard
writes** in the right-click menu. That holds for this tab until its program ends.

## Links

Hold `Ctrl` and click a web address, or a link that a program made. While the mouse is over it, the window shows where
it leads. Without the mouse, press `Ctrl+Shift+M`, move to the link and press `Shift+F10`.

- `http` and `https` addresses open in your browser. If the text of a link holds a web address of one site and the link
  leads to another, Xiu shows the real address and asks first. An address is what begins with `http://`, `https://` or
  `www.`. A bare name such as `example.com` is not taken for one, so look at the address that the window shows.
- A link to a file shows the file in its folder. Xiu never opens or runs it.
- All other links do nothing, and no link in a Telnet tab does anything. In an SSH tab web addresses work, but links to
  files do not: the files are on the other computer. In a WSL tab, file links work only for the drives of Windows, below
  `/mnt`.
- On Linux Xiu opens an address with `gio`, else with `xdg-open`. For a file it asks your desktop's file manager through
  `dbus-send`, else it opens the folder with the same two. If none of them works, the window says so for 15 seconds and
  shows the address. `Ctrl+Shift+C` copies it, when nothing is selected.

## Search and history

`Ctrl+Shift+F` opens the search. It looks through the screen and the history while you type, also over lines that
wrapped, and shows which match you are at and how many there are.

| Keys | What they do |
| --- | --- |
| `Enter`, `Shift+Enter` | next and previous match |
| `Alt+C` | tell capital from small letters, or not |
| `Esc` | close |

A tab keeps up to 10,000 rows, fewer if they need more than 32 MiB. All tabs together keep up to 256 MiB; beyond that
the oldest rows go, first those of the tabs you are not looking at. The history is not written to disk.

## HTML pages

Xiu can show an HTML file from your computer in a tab. Type its path on [the page of a new tab](#the-page-of-a-new-tab)
(`Ctrl+Shift+T`) and choose **Open page**, drop it on the window, or start `liminal-xiu --page FILE.html`. Pages
run no scripts. A page from a file uses no network and gets images and styles only from its own folder. Use them for files
that you trust. A few websites open in a tab, too: see [Sites in Xiu](#sites-in-xiu).

The circle at the top left, `F13` or `` Ctrl+Shift+` `` changes between the page and [the console](#the-console). The
page ends where [the row of tabs](#the-row-of-tabs) begins, so nothing of it lies under the row. Its tab has the name of
its file, and in the middle of the window's first line stand that name and the title that the page gives itself. So no
file can pass for the page of a new tab, and nothing on it can open a session.

| Keys | What they do |
| --- | --- |
| wheel, arrows, `PgUp`, `PgDn`, `Space`, `Shift+Space`, `Home`, `End` | scroll |
| drag the bar at the right edge | scroll; a click above or below its thumb goes a page |
| `Tab`, `Shift+Tab`, `Enter` | go through links and fields, and use them |
| `Alt+Left`, `Alt+Right` | back to the page before, and forward again |
| `Ctrl+A`, and the keys for copy and paste | select all, copy, paste into a field |
| `Shift+F10`, menu key | the page's own menu, if it has one |
| `Esc` | stop loading |
| `Ctrl+Shift+R` | load again |
| `Ctrl+Shift+H` | close the page |

A link to the web asks before it opens in your browser. Fields can be filled in, but forms are never sent. Images can be
PNG, JPEG and SVG; of a GIF the first picture is shown.

Xiu draws pages itself, without a browser. Text, tables, columns, flex boxes and grids look much as they do there. Pages
that need scripts, video or `iframe` do not work: open those in your browser. [HTML pages](PAGES.md) has what a page can
and cannot do.

### Sites in Xiu

Xiu shows the websites of a short list itself, in a tab and without a browser. The list is **Sites in Xiu** under
**Sessions & Preferences**. It begins empty. Type the hosts that you want there, with commas or
spaces between them; there can be 32. Each name stands for that host only, not for others that end in it.

Type the host or its `https://` address on the page of a new tab or in the line for an address, or start
`liminal-xiu --page https://demo.example.org/`. Any other web address opens in your browser, and so does every web
address that you click in the text of a terminal.

- The middle of the window's first line begins with the host that Xiu is connected to. After it comes the title that the
  page gives itself, which can say anything. The tab has the title.
- A page gets files from its own site only, over `https`. What it wants from elsewhere is left out: the window says how
  many files that were, and so does the hint of the tab. It runs no scripts, sends no forms, and gets no cookies and
  nothing from your computer. It can open no tab, no session and no program.
- Links within the site open in the same tab. A link to another site or to a download asks before it opens in your
  browser. Where the site wants a sign-in, Xiu says so and offers the browser.
- The page that you see stays until the next one is ready. `Esc` stops loading and breaks off the connection. If Xiu is
  arranging the new page at that moment, it finishes that beside the window and throws the page away; when two pages are
  being finished so, the next one waits for the first of them.
- `Ctrl+Shift+R` loads a page again and asks the site whether there is a newer version. Xiu does not ask by itself.
- If a page cannot be shown, a page of Xiu's own says why, with **Try again** and **Open in the browser**.

Xiu keeps no pages on the disk. While a page is open it holds a copy of it in memory. Of the site it keeps the host among
the last sessions, as it does for any website.

## Folders

A tab can show a folder: of this computer, of another one over SSH (`sftp://`), of an FTP server (`ftp://`), or a
[shared folder](#shares-of-other-computers) of another computer (`smb://`). It looks and
works the same for all of them, and you can copy and move files between any two of them. Open one from
[the page of a new tab](#the-page-of-a-new-tab), by its address or path, or with **Files of this computer** in the menu of an
[SSH](#ssh) tab.

At the top are back and forward, the four views, sorting, what can be done, and the search. At the left are your
favourites and the drives and servers. Drag a folder there to keep it. Below stand how much is chosen and how much room is
free. The views are icons, a list, a column for each folder, and one large picture with a strip below it. Each folder keeps
its view and its order. In the list a click on a heading sorts, a right click on it chooses what is shown, and a border
can be dragged; two clicks on it make it fit.

| Keys | What they do |
| --- | --- |
| `Alt+1` to `Alt+4` | icons, list, columns, large picture |
| arrows, `Home`, `End`, letters | go to a file; with `Shift` choose all up to it |
| `Ctrl+O`, `Ctrl+Down`, two clicks | open |
| `Enter`, `F2` | rename |
| `Space` | show a text or a picture large |
| `Alt+Enter` | what is known of the file |
| `Alt+Left`, `Alt+Right`, `Alt+Up` | back, forward, the folder above |
| `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `Ctrl+Shift+V` | copy, cut, paste, paste and move |
| `Ctrl+D`, `Ctrl+Shift+N`, `Ctrl+Z` | duplicate, new folder, undo a move or a name |
| `Delete` | to the recycle bin; on a server or a share for good, after a question |
| `Ctrl+F`, `Ctrl+L`, `Ctrl+H`, `F9` | search, type a path, hidden files, the list at the left |
| `Ctrl+I`, `Ctrl+J` | what is known of the chosen thing, at the right; the choices for this view |

**Groups.** **Groups …** in the menu of the sorting puts the things of a folder under headings: by kind, by the date they
were changed, or by size. Each heading says how many are under it, and under it the order that you chose holds. It works in
icons, in the list and in the columns; the strip of the large picture keeps the order without the headings. While a folder
has groups, the list does not open folders in their place. The groups are kept with the folder, like its view.

**Choices for each view.** `Ctrl+J`, or **Choices for this view …** in the menus, lists what the view you are in can
show: for icons their size and a line with the size of each file, for the list its columns, for the columns whether the last
one says what is known of a file, for the large picture whether the small ones have names. The list has two more columns,
the **rights** and the **ending**; a click on their heading sorts by them. The rights have a column only in a place that
tells them, such as a server over SSH or a Linux computer; elsewhere the line at the bottom says that there are none.

**What is known, at the right.** `Ctrl+I` shows beside the folder what is known of the thing you chose: its kind, size,
date, rights and where it is. With several chosen it says how many and how large together, with none it is the folder
itself. It needs a window that is at least 760 points wide, and says so in a narrower one. Nothing is fetched for it.

**New names for many.** Choose several and press `Enter` or `F2`. You can replace a part of each name, put something before
or after it, or give all one name with a number. The ending of a file stays. The form shows the first new names before
anything happens, and says what cannot be: two with one name, a name that is taken, a name that the place does not allow.
`Ctrl+Z` gives all the old names back at once. At most 2000 at a time.

**Zip archives.** **Pack into a zip archive** in the menu of what you chose writes one archive beside it, and **Unpack
beside it** puts what is in an archive into a new folder with its name. Both work in every place, also on a server, and
have a line at the bottom where you can hold and stop them. Nothing is written over: an archive or a folder of that name
gets a number. A name in an archive that would lead out of the new folder is not unpacked, neither is one with a
backslash in it or a link, and a file whose check sum is wrong is told and does not stay. Of two chosen things with one
name only the first is packed, and the other is told. Archives with a password, and those over 4 GB or with 65,535
things or more, are not read or written; the line says so. After a lost connection, going on finishes the same archive or
the same folder, and giving up takes away the file that was half written.

**Searching by more than the name.** Among the words of the search you can write what else the thing must be:

| Written | Found |
| --- | --- |
| `kind:picture` | a kind: `folder`, `file`, `picture`, `text`, `page`, `program` or `link` |
| `ending:pdf` | files with this ending |
| `size>10mb`, `size<500kb` | larger or smaller; `kb`, `mb`, `gb` or a plain number of bytes |
| `changed<7d`, `changed>30d` | changed in the last 7 days, or longer ago than 30 |
| `changed>2026-01-31`, `changed<2026-01-31` | changed after that day, or before it |

While you type it is this folder, with `Enter` all folders below it, too. **Search by kind, size or date …** in the menu
**More** is a form for the same. What a place does not tell of a thing, such as the size of a folder, is not found by it.
**Keep this search at the side** in the same menu puts it under **Searches** at the left, where a click does it again in
the folder where you did it; **Keep this search no longer** takes it off. Up to twelve are kept. A kept search of a server
is done again only in a tab of that server, and says so elsewhere.

**Dragging.** On one drive or server a file moves, to anywhere else it is copied. `Ctrl` always copies, `Shift` always
moves, `Esc` stops, and the last line says what will happen. A folder or a tab opens when you wait over it. You can drop
files of other programs on a folder: they are copied, and moved with `Shift`. On Windows you can also drag files of this
computer out of the window into other programs. With a finger, hold first and then drag.

**Nothing is written over without a question.** If a name is there already, you see both files with their size and date and
choose: skip, keep both, replace, or merge two folders. If the file changes there after you chose to replace it, both stay,
and the new one gets a number. What takes time has a line at the bottom, where you can hold it, stop
it and go on.

**Opening a file.** Texts and pictures are shown in the tab, and an HTML file of this computer as a [page](#html-pages).
For everything else Xiu asks before it hands the file to the program of your system. A file on a server is downloaded
into your folder for downloads first, also after a question, and is never started by itself.

**SFTP** uses the OpenSSH client of your system. It asks in the tab whether to trust a new computer, and for a password if
your keys are not enough. Xiu does not keep it. **Open a terminal here** starts a shell in the folder, but not where its
name has quotes or other characters that a shell could take for a command. **Attach to this computer** in the menu of the
folder makes it a drive or a folder of this computer, for as long as the tab stays open that then appears. That needs the
program `sshfs` (on Windows SSHFS-Win and WinFsp), which Xiu does not bring.

**FTP hides nothing.** Everybody on the way can read the files and the password. The tab says so all the time. Xiu asks for
the password at each connection and does not keep it. `ftps://` is not there: use `sftp://` if the server has it.

### Shares of other computers

`smb://computer/share/folder` opens a shared folder of another computer, the kind that Windows calls a network share
and that a NAS or Samba offers. You can also write it as Windows does, `\\computer\share\folder`. `smb://computer` alone
lists the shares of that computer, where your system tells them.

Xiu does not speak to the other computer itself and brings no program for it. It uses what your system has:

- **On Windows** the share is reached as Windows reaches it. If Windows has kept a name and a password for that computer,
  it uses them. If it needs them, **Windows asks in its own window**, once for a share in a tab; if you close that window,
  the folder says that you were not let in.
- **On Linux** the share must be connected already: mounted (`cifs`), or opened in the file manager of your desktop, which
  keeps it in a folder of its own while you are signed in. If it is not, the page says so. Xiu does not mount and installs
  nothing. `smb://computer` lists the shares of that computer that are connected.

Xiu never sees a password for a share, keeps none and writes none to a log. An address with a name or a password in it,
such as `smb://me:secret@computer/share`, is refused, and so is one with a port. Open only addresses of computers that
you know: to open a share, Windows offers that computer the account you are signed in with, as it does from its own file
explorer.

A computer that does not answer does not hold up the window. After eight seconds the folder says **The other computer does
not answer**, and **Connect again** tries once more. Xiu does not search the network: only shares that your system is
connected to, or that you opened before, have a card on the page of a new tab.

On a share a name is only a name: one with `..`, `:` or `\` in it is not opened. On Linux a link in the share that leads
out of it, into your own computer, is shown but not followed; neither is one that names a whole path, even into the
share. **Deleting on a share is for good**: there is no recycle bin there, and Xiu asks first. A share has no terminal.
What you download from it goes into your folder for downloads, and nowhere else.

## SSH

`ssh://user@host` starts the OpenSSH client of your system, with its own rules:

- The user name must be there.
- Only keys from your SSH agent are used. Add yours with `ssh-add`. On Windows the service "OpenSSH Authentication
  Agent" must run; it is off at first.
- Your SSH configuration and your key files are not read, and there is no login with a password.
- At a computer that you have not used before, Xiu shows the fingerprint of its key and asks. Compare it before you
  choose **Trust and continue**.
- If the key of a known computer has changed, Xiu does not connect. If you know why it changed, take the old key out
  with `ssh-keygen -R HOST` and connect again.

The keys you trust are kept by OpenSSH, not by Xiu, in the file `known_hosts` in the folder `.ssh` of your home. The
command `ssh` uses the same file.

If you need something else, type `ssh` in an ordinary tab. There it works as in any terminal, with your configuration.

## Telnet

`telnet://host` connects to another computer, or to a device such as a router or a serial server. Xiu speaks the protocol
itself and needs no other program. The port is 23 if you give none, as in `telnet://host:2323`. An IPv6 address stands in
brackets: `telnet://[::1]`.

**Telnet hides nothing.** Everybody on the way can read all of it, passwords too, and can change it. Use it only in a
network that you trust, and [SSH](#ssh) wherever the other side has it. The tab says so when it opens, and the row shows
`! not secret` at it all the time. Xiu sends no name and no password by itself and keeps none. An address with one in
it, as `telnet://name:password@host`, is refused: type them in the tab when you are asked.

- **While it connects**, the tab says so. If the name has several addresses, they are tried in turn, each for ten seconds.
  `Ctrl+C` or `Esc` stops. What you type before there is a connection is not sent.
- **When it is over**, the tab says why: refused, no answer, ended. `Enter` connects again.
- **A port that only sends text**, as that of a mail server, works too. Xiu shows what you type for as long as the other
  side does not say that it does. `Backspace` is sent like any other key: Xiu does not hold a line back to edit it.

**Telnet** in the menu of the tab and in the menu of its text has:

| Row | What it does |
| --- | --- |
| **Send Break** | the signal of that name, which routers and serial lines know |
| **Ask "Are you there?"** | a server that is still there answers with some text |
| **Enter sends** | what the `Enter` key sends, if lines do not end or end twice |
| **Xiu shows what you type** | when the server does not show it, always or never |
| **Letters** | the set of letters. UTF-8 is usual; older servers may use another one, such as `koi8-r` |
| **Disconnect** | hangs up. The tab stays |

These choices hold until you close the tab. To keep them, make a [profile](#profiles) with these words, in any order:

| Words | Values |
| --- | --- |
| `--enter` | `crlf`, `cr` or `lf` |
| `--echo` | `on` or `off` |
| `--text` | `utf-8`, `windows-1250`, `windows-1251`, `windows-1252`, `iso-8859-2`, `iso-8859-5`, `iso-8859-7`, `iso-8859-15`, `koi8-r`, `koi8-u`, `ibm866`, `shift_jis`, `euc-jp`, `euc-kr`, `gbk`, `big5` |

```text
profile new router telnet://192.0.2.1
profile set router args --enter cr --text koi8-r
```

## The program xiu

`xiu` gives a command to an open window. In a tab it talks to the window and the tab it is in, and in the console to
the window of the console. The commands are those of the first table under [Root](#root-xius-own-command-line):

```sh
xiu tab new
xiu tab new shell://
xiu tab rename 2 build
xiu profile set default size 18
xiu help
```

- From another terminal it finds the window by itself. If there are several, choose one: `xiu --window 1234 tab`. The
  number is the process ID; `xiu` lists them when it cannot choose.
- In a WSL tab of a Windows window, use `xiu.exe`. In an SSH or Telnet tab you are on the other computer, where there
  is no window. Classic mode has no window that `xiu` could command.
- It works for your own account only. If the window refuses a command, `xiu` says why.
- It opens at most eight tabs a minute, and no web pages or files.
- When it would change what a profile starts, the window asks you, and `xiu` ends with 4 without waiting for the answer.
- On Linux it needs `XDG_RUNTIME_DIR`, a private folder that the desktop makes when you log in.

[All commands](USAGE.md#xiu) and what `xiu` ends with are on a page of their own, as is
[who may change a window](USAGE.md#who-may-change-a-window).

## Where the settings are

| What | Windows | Linux |
| --- | --- | --- |
| profiles, and Root's keyboard layout | `%LOCALAPPDATA%\Liminal\Xiu\profiles.txt` | `~/.local/state/liminal-xiu/profiles.txt` |
| place of the window, moving picture, row of tabs, opacity, [frames a second](#frames-a-second), the text's switch-on effect, whether the shell is on at the start, what a new tab is, whether Xiu asks before quitting, the [sites in Xiu](#sites-in-xiu), the last sessions, the favourites and the look of [folders](#folders) | registry, `HKEY_CURRENT_USER\Software\Liminal\Xiu` | `window.toml` beside it, on Wayland `window-wayland.toml` |
| drawn letters, to start faster | `%LOCALAPPDATA%\xiu\cache\glyphs` | `~/.cache/xiu/glyphs` |
| where Xiu [last failed](#when-something-does-not-work), if it ever did | `%LOCALAPPDATA%\Liminal\Xiu\crash.txt` | `~/.local/state/liminal-xiu/crash.txt` |

On Linux `XDG_STATE_HOME` and `XDG_CACHE_HOME` are followed if they are set. If you set `LIMINAL_XIU_STATE` to a folder,
all but the drawn letters are kept there on both systems.

To turn off the effect with which the text comes on and goes off, close Xiu and set `effect` to `off` beside the place
of the window: on Windows with `reg add HKCU\Software\Liminal\Xiu /v effect /d off`, on Linux with the line
`effect = "off"` in that file, on a line of its own that ends with a line break like the others (Xiu does not
write to a file whose last line has none). `on`, or no such value, turns it on again.

To have the shell shown as soon as the window opens, set `shell` to `on` in the same way: with
`reg add HKCU\Software\Liminal\Xiu /v shell /d on`, or with the line `shell = "on"`. `off`, or no such value, starts
with the shell hidden. Beside it Xiu keeps `tip` as `off` once you have brought the shell up, and then no longer says how.

Whether the frames a second are shown is the value `frames` there, `on` or `off`. Whether closing the window asks about
the programs in its tabs is `ask-quit`, `on` or `off`; without it Xiu does not ask.

Xiu writes no passwords or keys into them. To begin again with the settings Xiu came with, close it and delete
`profiles.txt`. To remove all traces, delete all four. The letters can be deleted at any time; Xiu makes them again.

If `profiles.txt` is damaged, Xiu says so once, starts with its own settings and leaves the file alone. Until the
file is repaired or deleted, changes last only as long as the window.

## What a tab inherits

- A program in a tab gets the variables that Xiu was started with, as in any other terminal. That includes keys and
  tokens that you keep in variables.
- Left out are the marks of the terminal that started Xiu (such as `WT_SESSION`, `VTE_VERSION` and `TMUX`), what a shell
  keeps for itself (`PWD`, `OLDPWD`, `SHLVL`, `_`), and Xiu's own `LIMINAL_*` and `XIU_*`.
- Added are `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=liminal-xiu`, `TERM_PROGRAM_VERSION`, and
  `XIU_SOCKET` and `XIU_TAB` for the program `xiu`. On Linux also `LANG=C.UTF-8` if no language is set.
- On Windows a new tab also has what you changed in the variables of your account or the system since Xiu started,
  such as `PATH`.
- The SSH client of an `ssh://` tab gets only a few variables and your agent. None but `TERM` goes to the other
  computer.

## Starting Xiu with options

| Command | What it does |
| --- | --- |
| `liminal-xiu --no-animation` | opens the window without movement behind the text, and without the effect when the text is hidden or shown |
| `liminal-xiu --page FILE.html` | opens a [page](#html-pages) |
| `liminal-xiu --page https://HOST/` | opens a [site in Xiu](#sites-in-xiu), if its host is in the list |
| `liminal-xiu --classic` | runs one shell in Classic mode |
| `liminal-xiu --version`, `liminal-xiu --help` | prints the version, the options |

**Classic mode** draws one shell as text in the terminal where you started Xiu. It has no tabs, and it ends with the
shell. Xiu uses it by itself when you start it from a terminal and there is no usable graphics driver.

On Windows, start Classic mode so that the shell waits for it. Otherwise both read the keyboard. In Command Prompt and
in PowerShell:

```bat
start /wait liminal-xiu --classic
```

```powershell
Start-Process liminal-xiu --classic -NoNewWindow -Wait
```

These variables are read at the start:

| Variable | What it does |
| --- | --- |
| `LIMINAL_XIU_STATE=FOLDER` | keeps [settings](#where-the-settings-are) in that folder |
| `LIMINAL_XIU_BACKEND=vulkan` or `gl` | draws only with Vulkan or only with OpenGL. Otherwise Vulkan is tried first |
| `LIMINAL_XIU_WINDOW=wayland` or `x11` | Linux: which kind of window to open |
| `RUST_LOG=debug` | writes more into the [log](#when-something-does-not-work) |

[All switches](USAGE.md#liminal-xiu) are on a page of their own, also those that draw a picture without a window.

## When something does not work

- **No window, or a wrong picture.** Try the other way of drawing: set `LIMINAL_XIU_BACKEND` to `gl`, or to `vulkan`.
  On Linux also try `LIMINAL_XIU_WINDOW=x11`. `liminal-xiu --classic` needs no graphics driver.
- **Xiu closed with a notice, or Root says that the graphics failed.** After an error in drawing Xiu starts its
  drawing again and your tabs go on; when it fails seven times in a row, Xiu closes them and says so. An error in another
  part of Xiu closes the window and its tabs at once. Each
  failure is written into the small file [`crash.txt`](#where-the-settings-are), in place of the one before: the time,
  the version, the place in Xiu's source, the kind of failure, the way of drawing, and what the graphics library said.
  No text from your tabs is in it, and Xiu sends it nowhere. Add it when you report the fault.
- **Is it a setting?** Start Xiu with an empty folder for its settings. Your own stay as they are.

  ```sh
  LIMINAL_XIU_STATE="$PWD/xiu-trial" liminal-xiu
  ```

  ```powershell
  $env:LIMINAL_XIU_STATE = "$PWD\xiu-trial"; liminal-xiu
  ```

- **There is no text and typing does nothing.** The text is hidden. Click `λ` or a tab in the
  row, or the circle at the top left, or press `` Ctrl+Shift+` `` or `F13`.
- **The text stands askew.** Press `Ctrl+Shift+0`.
- **A key does something else than you expect.** `keyscan` in Root shows what the key sends. Under **Menu**,
  **Sessions & Preferences**, **Keyboard** is a picture of the layout.
- **An SSH tab says that the key was refused.** Look with `ssh-add -l` whether your agent has the key.
- **Another computer does not know `xterm-256color`.** That is what Xiu calls itself. Programs there say `unknown
  terminal type` or `Error opening terminal`, or draw wrongly. Type `export TERM=xterm` there: the keys stay the same,
  with fewer colours. [For good](CAPABILITIES.md#when-another-computer-does-not-know-the-name), install the package
  with terminal descriptions (terminfo) there or copy the entry.
- **`xiu` finds no window.** Is one open, and does it belong to the same account? On Linux, is `XDG_RUNTIME_DIR` set?

On Linux Xiu writes its log to the terminal it was started from. On Windows it has no terminal, so the log is only there
if you send it to a file. In Command Prompt and in every shell of Linux:

```sh
liminal-xiu 2> xiu.log
```

In PowerShell: `Start-Process liminal-xiu -RedirectStandardError xiu.log`

Xiu does not write into it what you type or what programs print, but the message of an error in Xiu itself can quote a
piece of it. `RUST_LOG=debug` adds more, also from the libraries that Xiu uses. Read a log before you send it to
somebody. How to report a fault is in the
[README](../README.md#reporting-a-fault).
