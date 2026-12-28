# Profiles in detail

The [guide](GUIDE.md#profiles) lists the settings of a profile and says how to change them. This page has the rest: how
a program is found and given its words, who may change what starts, what wins when a setting has several sources, and the
file.

- [What opens](#what-opens)
- [A program of your own](#a-program-of-your-own)
- [Who may change what starts](#who-may-change-what-starts)
- [What wins](#what-wins)
- [The file profiles.txt](#the-file-profilestxt)

## What opens

- When the text of the window is first shown, which a startup list does at once, its [console](GUIDE.md#the-console)
  starts with the default profile: its shell, folder, colours and font. If that profile is no shell on this computer, such as an `ssh://` one, the console runs the shell of your
  account and only looks like the profile.
- Then each profile of the startup list gets a tab in front of the console, in this order. A name can be there several
  times, also that of the default profile. Without a list tab 1 is
  [the page of a new tab](GUIDE.md#the-page-of-a-new-tab), or the default profile if new tabs are set so. If one cannot
  start, the others still do. If nothing can, Root is there.
- On that page `Enter` on the empty line opens the default profile, a name opens that profile. An address such as
  `shell://` opens without a profile, with the settings Xiu came with.
- A tab keeps what it was opened with. `Enter` on a tab that failed or ended starts the same again, even if the profile
  was changed or deleted since.

## A program of your own

`program` belongs to `shell://` profiles. It is a full path, or a plain name such as `pwsh`, `zeta`, `fish` or `htop`.

- A name is looked up in the folders of the `PATH` that the tab gets, on Windows with the endings `.com`, `.exe`, `.bat`
  and `.cmd` in this order. The current folder, relative entries of `PATH` and relative paths do not count.
- `args` are its words, up to 32, separated by spaces. Put double quotes around a word with spaces, and write `""` for a
  quote inside: `-c "echo ""hi"""`. A backslash is an ordinary letter. Nothing is expanded, and no shell reads them.
- `-` empties `program`, and `args` with it.

Without a `program`, Windows starts Windows PowerShell, and Linux the login shell of your account, else the one in
`SHELL`, else `sh`.

### Quoting on Windows

A program on Windows gets one line of text and takes it apart itself. Xiu writes it by the rules of the one that reads
it.

| Program | Its words |
| --- | --- |
| any other than the two below | By the rules of the C runtime: spaces, quotes, `&`, `%` and a backslash at the end arrive as they are |
| `cmd.exe` | What follows `/c`, `/k` or `/r` is one command. Words with spaces or signs are quoted one by one |
| a batch file (`.bat`, `.cmd`) | The system's `cmd.exe` runs it, with the same quoting |

`cmd.exe` replaces `%` within quotes too, and a batch file reads its words a second time, where an `&` could start
another program. So for both a word with `"`, `%`, `!`, `^`, `&`, `|`, `<` or `>` is refused, and a batch file with a `%`
in its path. The tab says so. Put such a command into a batch file of its own, or use PowerShell.

## Who may change what starts

What you change in Root by typing or in the settings holds at once. The window asks first when `xiu`, which any program
in a tab can run, or a line of which any part was pasted into Root would change what starts:

- `program`, and `args`, `folder` and `name` of a profile that has a program,
- which profile is the default or opens with the window, if that one has a program.

The question shows the whole command, its folder and when it starts. `Enter` and `Esc` mean no. A yes counts only when the
whole question has been on the screen for a second and nothing has changed since. Several changes that wait are one
question about their result. After a no, `xiu` cannot make the window ask again for a minute.

What a program writes to the screen never reaches a profile. But a program that runs as you can write `profiles.txt`
itself, as it can write your shell's startup files, and Xiu cannot tell it from you. When a window reads the file again
and finds that a profile starts something else, it names that profile in Root.

## What wins

From left to right, the first that is there.

| Setting | |
| --- | --- |
| Text size | zoom of the tab, `size` of the profile, 16. Then the scale of the display |
| Font | `font` of the profile, if it is installed; the system's monospace font; any monospace font. A character that is not in it comes from another font, else it is an empty box |
| Colours | what the program in the tab sets, `scheme` of the profile if it is `amber` or `ice`, light grey on black |
| Moving picture | `scheme` of the profile in front if it is `ball` or `mystify`, the last `scheme set`, none |
| Opacity | solid under high contrast or with the system's transparency effects off, `opacity` of the profile in front, the last `opacity`, 100 |
| Keyboard layout | what was chosen for the tab, `layout` of the profile, `system`. A tab without a profile shares Root's layout |
| History | `scrollback` of the profile, 10,000 rows, and always at most 32 MiB for a tab and 256 MiB for all |

**High contrast and less motion** follow the system. On Linux Xiu looks for `Net/ThemeName` and `Gtk/EnableAnimations`
in the desktop's XSETTINGS, then in `settings.ini` of GTK 4 and 3, and for the animations also in `kdeglobals`. A theme
whose name ends in `HighContrast` or `HighContrastInverse` counts as high contrast. With less motion nothing moves behind
the text, and the bell does not flash.

## The file profiles.txt

[Where it is](GUIDE.md#where-the-settings-are) depends on the system. It is plain text, holds no secret, and belongs to
your account. On Linux only you can read it. It looks like this, with a tab between the columns:

```text
liminal-xiu profiles 1
layout = german
[profiles]
VERSION   DEFAULT   STARTUP
NAME   URL   FOLDER   LAYOUT   SCHEME   SCROLLBACK   BELL   and more
[end]
```

- `layout` is Root's keyboard layout.
- The first row names the version of the rows, the default profile and the startup list with commas. One row for each
  profile follows. `VERSION` is `1`; with `1+args` a column `args` follows `BELL`; with `2` the columns font, size, line
  height, letter spacing and padding; with `3` `args` and those five. A program stands behind them, as `program=` and
  `program-args=`, and an opacity as `opacity=`.
- There is room for 64 profiles and 4,096 characters in all.

Change it by hand only while no window is open. What Xiu does with it:

- Without a file it starts with its own settings, and writes nothing until you change something.
- A setting that makes no sense is replaced by the one Xiu came with, and named once in Root. Lines and columns that this
  version does not know are kept.
- A file that is cut off, damaged, over 64 KiB, or from a newer version is left alone. Xiu says so once and starts with
  its own settings, and changes last only as long as the window. When the file is repaired or removed, the next change is
  saved again, together with those made meanwhile.
- A save writes a new file beside it (`profiles.txt.new`) and puts it in place of the old one. `profiles.lock` keeps two
  windows apart.
- If two windows are open, each makes its own changes on what the file holds. Where both changed the same setting, the
  first stays, and the other window says so in Root.
