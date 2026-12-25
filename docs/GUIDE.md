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
- [SSH](#ssh)
- [The program xiu](#the-program-xiu)
- [Where the settings are](#where-the-settings-are)
- [What a tab inherits](#what-a-tab-inherits)
- [Starting Xiu with options](#starting-xiu-with-options)
- [When something does not work](#when-something-does-not-work)

## First start

Start `liminal-xiu`. A window opens with [the row of tabs](#the-row-of-tabs) as its last line, and nothing else yet:
your shell is there, but hidden. Click the `λ` at the left of the row or the circle at the top left, or press
`` Ctrl+Shift+` `` or `F13`, and it comes up: Windows PowerShell on Windows, the shell of your account on Linux. This is
[the console](#the-console) of the window. What you open beside it gets a [tab](#tabs). A line above the row says how
to bring the shell up, until you have done it once.

If you want the shell on from the start, [set it so](#where-the-settings-are). It is also on where a
[profile](#profiles) is set to open with the window, and `--page` shows its page.

At the top left are four symbols and a word. Each symbol has a key, if your keyboard has it:

| Symbol | Key | What it does |
| --- | --- | --- |
| Circle | `F13` | Hides the text, and shows it again. Red while the text is shown, grey while it is hidden |
| Green triangle | `F14` | Minimises the window |
| Blue square | `F15` | Maximises the window, or makes it small again |
| Yellow X | `F16` | Closes the window |
| **Menu** | | New tab, settings, help and more |

In the middle of that line stands the title of what is in front: the one that its program sets, or the name of the tab,
or the title of a [page](#html-pages). A narrow window leaves it out.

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
| `opacity cells on` | lets cells through too to which a program gave a colour of its own. They stay solid otherwise |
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

## The console

Every window has one terminal of its own, the console. It runs the shell of your default profile, starts when you first
show it and stays as long as the window. It has no tab, and `Ctrl+Shift+W` does not close it. In commands it is number 0:
`tab 0` goes there. If you want several shells in it, run `tmux` or the like there.

**Go to the console** with a click on `λ` at the left of [the row of tabs](#the-row-of-tabs), with `Ctrl+Alt+Home`, or
with `Ctrl+Tab` past the first or the last tab. There is no `Ctrl+0` for it: that key puts the text back to its size.
While the console is in front and its text is shown, the `λ` is bold on a red ground. Its state shows
when the mouse rests on `λ`, and a right click shows its address too.

**When its shell ends**, the console says so, and `Enter` starts it again. When you close the last tab, the console is
in front, and the window stays open.

If your default profile is no shell on this computer, such as an `ssh://` address, the console runs the shell of your
account with the colours and the font of that profile. If no profile is set to open with the window, the default one
then opens in a tab.

## Tabs

A tab is a session that you started or connected to: a shell, a program, WSL or another computer.

**Open a tab** with `Ctrl+Shift+T`, a click on `+` in the row of tabs, or **New tab…** in a menu. The address line then
takes the place of the row, with your profiles beside it. `Enter` on the empty line opens your default profile. `Esc` or
a click elsewhere brings the row back. Or type one of these first:

| You type | You get |
| --- | --- |
| the name of a profile | a tab with that profile. The list shows the names that fit; `Up` and `Down` go through them, and a click opens one |
| `shell://` | your shell |
| `wsl://` | your default WSL distribution (Windows only) |
| `ssh://user@host` or `ssh://user@host:2222` | another computer over [SSH](#ssh) |
| `https://example.org` | the page in your browser |
| `file:///home/me/a.txt` or `file:///C:/folder/a.txt` | the file shown in its folder; it is not opened. Write the path with `/`; `%`, `#` and `?` are not allowed in it |
| the path of an `.html`, `.htm` or `.xhtml` file | after a question the file as a [page](#html-pages) in the window |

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

Tabs with WSL or SSH always ask, because Xiu cannot see what runs there. If you leave the shell on Windows while
programs that it started still run, Xiu names them and asks whether to close them too. Closing the window goes through
its tabs one by one with the same questions, and then asks for the console.

**When a program ends or cannot start**, the tab stays and says so. `Enter` starts it again.

### The row of tabs

The row shows `λ` at the left, the button of [the console](#the-console), then each tab with its number and its name. The
number is the one of `Ctrl+1` to `Ctrl+9`. The selected tab stands on a block of its own colour; while the console is in
front, the ground of `λ` is red and no tab is selected. `+` behind the last tab opens a new one. Without a tab the row
has only `λ`, `+` and its right side.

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

What the window has to tell you, such as a command that failed or where a link leads, stands on a line of its own beside
the row, over the text, and goes again.

**A tab is named by the program that runs in it now**, such as `bash`, `powershell`, `vim` or `htop`, and by its shell
again when that program ends. Xiu looks once a second. A name that you gave the tab stays. Xiu cannot see into WSL or
into another computer: a WSL tab has the name of its profile, and an `ssh://` tab the `user@host` of its address. The
title that a program sets is the title of the window, and stands in the middle of its first line.

On Linux that program is the one that has the terminal. Windows does not say which one has it. There Xiu names `ssh`,
`mosh` or `mosh-client` if the tab started one, otherwise the last program that the tab started and that is not a
shell. So a program that uses `ssh` itself, as `git fetch` can, is shown as `ssh` while that runs.

**A tab on another computer has a colour that nothing else in the row has**, purple or, in the vivid colours, magenta.
That is an `ssh://` tab, and any other tab while `ssh`, `mosh` or `mosh-client` runs in it. A name that you gave such a
tab has the word `remote` before it.

**At the right stand small plug-ins**, as Xiu comes `load date time host`:

| Plug-in | What it shows |
| --- | --- |
| `load` | bars for how busy the processors were at its last 16 looks, one every five seconds, then that share in percent and three numbers for the last 1, 5 and 15 minutes |
| `date`, `time` | the day and the local time |
| `host` | the name of this computer. While an `ssh://` tab is selected, the name of the other one, in the colour of that tab |

On Linux the three numbers are the system's own load. Windows keeps none: there they are the number of busy
processors, which Xiu averages from the system's time counters every five seconds since the row was first shown. They
are not looked at while the window is hidden or minimised. The load is green, yellow from 70 % of the processors and red
from all of them. The bars, and on Windows the numbers, cannot pass 100 % and are red from 95 %.

In Root, `row` shows what is set. `row set time host` chooses the plug-ins and their order, `row set none` takes them
away, and `row colours vivid` or `row colours classic` chooses the colours of the row. Under high contrast the row is
black, white and grey.

When the row is too narrow for everything, the tabs come first. At the right the three numbers go, then the bars, the
percent, the date, the time and the host. After that the names of the tabs get shorter, and at last the row shows only
the tabs around the selected one.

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
| `tab` or `tab list` | lists the console as 0, then the tabs from 1. Also `tab 0`, `tab 2`, `tab next`, `tab prev`, `tab new shell://`, `tab close 2`, `tab rename 2 build` |
| `open ssh://me@server` | opens an address in a new tab |
| `profile` | shows and changes [profiles](#profiles) |
| `scheme list`, `scheme set ball`, `scheme set none` | the moving picture behind the text: `ball`, `mystify` or none |
| `mystify on`, `mystify off` | starts and stops its movement |
| `row`, `row set time host`, `row set none`, `row colours vivid`, `row at top` | the right side, the colours and the place of [the row of tabs](#the-row-of-tabs) |
| `opacity 80`, `opacity cells on`, `opacity blur on` | how [see-through](#a-see-through-window) the window is |
| `right-click menu`, `right-click program` | what a [right click](#the-mouse) does over a program that takes the mouse |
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
| `preferences`, `keyboard`, `new-tab` | open the settings, the keyboard page, the address line |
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
| `url` | what the tab opens: `shell://`, `wsl://`, `ssh://...` and the other [addresses](#tabs) | `shell://` |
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
| `startup` | the profiles that open in tabs with the window, in front of the console, such as `work,work,default`. There is one such list, whichever profile you name | none: the console alone |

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
and `-C`. For example, on Windows:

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
| `Ctrl+Shift+T` | open the address line for a new tab |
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
| `Tab`, `Shift+Tab` | go through the buttons, an open search, `λ`, the tabs with their crosses, and `+`; while the address line is open, through the buttons and that line |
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

A click into another program or `Alt+Tab` closes nothing: menus, settings, questions, the search and the address line
are there when you come back, on the same row and with what you typed. The click that brings the window to the front
does nothing else to them; the next one counts. Only the symbols that minimise, maximise and close, the strip and the
edges of the window take the first click too. Close what is open before you drop a file on a tab. A question whether a
program may have the keys still ends after half a minute.

Where the window is too small for a panel, the panel takes the room there is and its lines scroll. The page that
`xiu menu` shows in Root is text in the terminal, and stays so.

Where Xiu asks whether to paste several lines, to open a page or a web address, to trust a computer, to allow a program
something or to let a profile start something else, `Enter` alone means no.

### Writing in the address line, the search and Root

| Keys | What they do |
| --- | --- |
| `Left`, `Right`, `Home`, `End` | move |
| `Ctrl+Left`, `Ctrl+Right` | move by a word |
| the same with `Shift` | select |
| `Ctrl+A` | select all |
| `Backspace`, `Delete` | delete a letter, with `Ctrl` a word |
| the keys for paste | paste |
| `Tab`, `Shift+Tab` | leave the address line or the search for the rest of the window; in Root `Tab` completes |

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
whether you want its name or the page.

Programs in a tab cannot read the clipboard. They can write to it only after you choose **Allow OSC 52 clipboard
writes** in the right-click menu. That holds for this tab until its program ends.

## Links

Hold `Ctrl` and click a web address, or a link that a program made. While the mouse is over it, the window shows where
it leads. Without the mouse, press `Ctrl+Shift+M`, move to the link and press `Shift+F10`.

- `http` and `https` addresses open in your browser. If the text of a link holds a web address of one site and the link
  leads to another, Xiu shows the real address and asks first. An address is what begins with `http://`, `https://` or
  `www.`. A bare name such as `example.com` is not taken for one, so look at the address that the window shows.
- A link to a file shows the file in its folder. Xiu never opens or runs it.
- All other links do nothing. Neither do links in SSH tabs. In a WSL tab, file links work only for the drives of
  Windows, below `/mnt`.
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

Xiu can show an HTML file from your computer. Type its path into the address line (`Ctrl+Shift+T`) and choose **Open page**, drop it on
the window, or start `liminal-xiu --page FILE.html`. Pages run no scripts and use no network. They get images and styles only from their own
folder. Use them for files that you trust.

The circle at the top left, `F13` or `` Ctrl+Shift+` `` changes between the page and the terminal. The terminal
comes and goes over the page [as it does elsewhere](#first-start). The page ends where [the row of tabs](#the-row-of-tabs)
begins, so nothing of it lies under the row, and a tab or `λ` that you choose there shows the terminal. The title of the
page, or its file name if it has none, stands in the middle of the window's first line.

| Keys | What they do |
| --- | --- |
| wheel, arrows, `PgUp`, `PgDn`, `Space`, `Shift+Space`, `Home`, `End` | scroll |
| `Tab`, `Shift+Tab`, `Enter` | go through links and fields, and use them |
| `Alt+Left` | back to the page before |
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

## The program xiu

`xiu` gives a command to an open window. In a tab it talks to the window and the tab it is in, and in the console to
the window of the console. The commands are those of the first table under [Root](#root-xius-own-command-line):

```sh
xiu tab new shell://
xiu tab rename 2 build
xiu profile set default size 18
xiu help
```

- From another terminal it finds the window by itself. If there are several, choose one: `xiu --window 1234 tab`. The
  number is the process ID; `xiu` lists them when it cannot choose.
- In a WSL tab of a Windows window, use `xiu.exe`. In an SSH tab you are on the other computer, where there is no
  window. Classic mode has no window that `xiu` could command.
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
| place of the window, moving picture, row of tabs, opacity, the text's switch-on effect, whether the shell is on at the start | registry, `HKEY_CURRENT_USER\Software\Liminal\Xiu` | `window.toml` beside it, on Wayland `window-wayland.toml` |
| drawn letters, to start faster | `%LOCALAPPDATA%\xiu\cache\glyphs` | `~/.cache/xiu/glyphs` |

On Linux `XDG_STATE_HOME` and `XDG_CACHE_HOME` are followed if they are set. If you set `LIMINAL_XIU_STATE` to a folder,
the first two are kept there on both systems.

To turn off the effect with which the text comes on and goes off, close Xiu and set `effect` to `off` beside the place
of the window: on Windows with `reg add HKCU\Software\Liminal\Xiu /v effect /d off`, on Linux with the line
`effect = "off"` in that file, on a line of its own that ends with a line break like the others (Xiu does not
write to a file whose last line has none). `on`, or no such value, turns it on again.

To have the shell shown as soon as the window opens, set `shell` to `on` in the same way: with
`reg add HKCU\Software\Liminal\Xiu /v shell /d on`, or with the line `shell = "on"`. `off`, or no such value, starts
with the shell hidden. Beside it Xiu keeps `tip` as `off` once you have brought the shell up, and then no longer says how.

Xiu writes no passwords or keys into them. To begin again with the settings Xiu came with, close it and delete
`profiles.txt`. To remove all traces, delete all three. The letters can be deleted at any time; Xiu makes them again.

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
- **Is it a setting?** Start Xiu with an empty folder for its settings. Your own stay as they are.

  ```sh
  LIMINAL_XIU_STATE="$PWD/xiu-trial" liminal-xiu
  ```

  ```powershell
  $env:LIMINAL_XIU_STATE = "$PWD\xiu-trial"; liminal-xiu
  ```

- **There is no text and typing does nothing.** The text is hidden, as it is when Xiu starts. Click `λ` or a tab in the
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

Xiu does not write into it what you type or what programs print. `RUST_LOG=debug` adds more, also from the libraries
that Xiu uses. Read a log before you send it to somebody. How to report a fault is in the
[README](../README.md#reporting-a-fault).
