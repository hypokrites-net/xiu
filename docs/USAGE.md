# Switches, commands and variables

This page is for looking things up. How to use Xiu is in the [guide](GUIDE.md).

- [liminal-xiu](#liminal-xiu)
- [Pictures without a window](#pictures-without-a-window)
- [xiu](#xiu)
- [Who may change a window](#who-may-change-a-window)
- [Variables](#variables)

## liminal-xiu

| Command | What it does |
| --- | --- |
| `liminal-xiu` | opens the window, with the shell [hidden](GUIDE.md#first-start) |
| `liminal-xiu --no-animation` | opens it without movement behind the text |
| `liminal-xiu --page FILE.html` | opens it with a local [page](PAGES.md); also together with `--no-animation`. An address as `https://HOST/` opens a [site in Xiu](GUIDE.md#sites-in-xiu) |
| `liminal-xiu --classic` | draws one shell as text in the terminal it is started from; no other switch goes with it |
| `liminal-xiu --version`, `-V` | prints the version |
| `liminal-xiu --help`, `-h` | prints the switches |
| `liminal-xiu perf` | measures Xiu, see [Measuring Xiu](PERF.md) |

If there is no usable graphics driver and Xiu was started from a terminal, it goes to Classic mode by itself and says why.
Your terminal is put back as it was when Classic mode ends.

On Windows a release build is a program with a window, and a shell does not wait for such a program. What `--version`,
`--help` or `--snapshot` print then comes after the next prompt, and Classic mode has to be
[started so that the shell waits](GUIDE.md#starting-xiu-with-options).

## Pictures without a window

`liminal-xiu --snapshot FILE.png` draws [Root](GUIDE.md#root-xius-own-command-line) with your graphics driver, writes the
picture to the file and ends. These switches go with it:

| Switch | Values |
| --- | --- |
| `--size WxH` | the size, `960x540` if not given |
| `--scale S` | `0.5` to `4`, `1` if not given |
| `--overlay` | shows the text, which is hidden otherwise |
| `--type TEXT` | types a line and presses `Enter`. It can be given several times, and needs `--overlay` |
| `--time T` | seconds into the movement behind the text, `2` if not given |
| `--no-animation` | no movement behind the text |
| `--maximised` | the symbols as in a maximised window |
| `--hover SYMBOL` | the mouse over `circle`, `triangle`, `square` or `x` |
| `--page FILE.html`, `--scroll Y` | a page, moved up by Y pixels; none of the web |
| `--bench SECONDS` | then draws 60 pictures a second for that long and prints what they cost |

```sh
liminal-xiu --snapshot help.png --overlay --type "help"
```

The commands `keymap` and `keyscan`, and those for a tab, need the window.

## xiu

`xiu` sends one command to an open window and prints the answer:

```text
xiu [--window PID] COMMAND
```

`--window PID` chooses the window by its process ID, if several are open. `--help` or `-h` lists the commands, and
`--version` prints the version. Both work without a window.

A value of several words is one word for your shell: `xiu profile set ubuntu args "-d Ubuntu"`.

| Command | What it does |
| --- | --- |
| `xiu help [COMMAND]` | lists the commands, or explains one |
| `xiu version` | the version of Xiu |
| `xiu backend` | what draws the window |
| `xiu root` | goes to [Root](GUIDE.md#root-xius-own-command-line), Xiu's own command line |
| `xiu console` | goes to [the console](GUIDE.md#the-console), the terminal of the window that has no tab |
| `xiu tab`, `xiu tab list` | lists the console as 0, and then the tabs from 1 |
| `xiu tab N`, `xiu tab next`, `xiu tab prev` | goes to a tab, or with 0 to the console, and shows the text if it is hidden |
| `xiu tab new` | opens a tab with [the page on which one chooses the session](GUIDE.md#the-page-of-a-new-tab), or with the default profile if new tabs are set so |
| `xiu tab new URL`, `xiu open URL` | opens a tab with an address such as `shell://` |
| `xiu tab close [N]`, `xiu tab rename N TITLE` | closes, renames a tab |
| `xiu title TEXT` | sets the title until a program changes it |
| `xiu overlay [on\|off\|toggle]` | shows and hides the text |
| `xiu times on\|off` | shows at each row when it arrived |
| `xiu scene reset` | puts a turned text flat again |
| `xiu scheme list` | lists the moving pictures behind the text, and marks the present one |
| `xiu scheme set NAME\|none` | chooses one |
| `xiu mystify [on\|off]` | starts and stops its movement |
| `xiu row` | shows the plug-ins at the right of [the row of tabs](GUIDE.md#the-row-of-tabs), its place and its colours |
| `xiu row set NAME...\|none` | chooses the plug-ins and their order: `load`, `gpu`, `date`, `time`, `host` |
| `xiu row colours classic\|vivid` | chooses the colours of the row |
| `xiu row at bottom\|top` | puts the row at the bottom of the window, or below the strip at the top |
| `xiu opacity [30-100]` | shows and sets how [see-through](GUIDE.md#a-see-through-window) the window is, in percent |
| `xiu opacity cells on\|off`, `xiu opacity blur on\|off` | lets coloured cells through too, blurs what is behind |
| `xiu right-click [menu\|program]` | shows and sets what a [right click](GUIDE.md#the-mouse) does while a program takes the mouse |
| `xiu new-tabs [page\|default]` | shows and sets what a new tab is: that page, or the default profile at once |
| `xiu recent [on\|off\|clear]` | keeps the last sessions for that page, or not, or forgets them |
| `xiu frames [on\|off]` | shows and sets whether the [frames a second](GUIDE.md#frames-a-second) stand in the first line |
| `xiu profile list` | lists the profiles, the default and the startup list |
| `xiu profile show NAME` | shows the settings of a profile, and the startup list |
| `xiu profile set NAME FIELD VALUE` | changes a [setting](GUIDE.md#profiles) |
| `xiu profile new NAME [URL]` | makes a profile, for `shell://` if no address is given |
| `xiu profile delete NAME` | deletes a profile that is not the default and does not open with the window |

It ends with 0 when the command was done, 1 when it failed, 2 for a mistake in the command, 3 when no window answered,
and 4 when the window refused. Where a change of a profile would start something else, the
[window asks first](PROFILES.md#who-may-change-what-starts), and `xiu` ends with 4 without waiting for the answer.

## Who may change a window

`xiu` works for the account that opened the window. Inside a tab it finds the window and the tab by itself, through
`XIU_SOCKET` and `XIU_TAB`. In a tab with WSL of a window on Windows use `xiu.exe`.

From elsewhere a command that changes something needs the same login as the window: on Windows the same Windows session,
on Linux the same desktop. Other callers can only ask, for example `xiu version` and `xiu scheme list`.

On Linux Xiu goes by the control group (cgroup) in which systemd or elogind put each program:

- Both in the same login (`session-N.scope`), or both among the desktop's programs and services (`app.slice`,
  `session.slice` of `user@UID.service`): allowed.
- The window in a login and the caller among those programs and services: allowed. Cinnamon, XFCE and sway run that way.
  The other way round is refused, because such a caller can be a login over SSH.
- A login over SSH, another console, or a container: refused.
- In WSL with systemd, terminals of the same user count as one login. Without systemd only a tab can change the window.
- What a tab started is always allowed.

If a command is refused although it should not be, type it in a tab of the window.

This keeps out mistakes, not attacks. A program that runs as you can start another one as a service of your account, and
it can change your files anyway. Another account cannot reach the window at all.

## Variables

Xiu reads these when it starts:

| Variable | What it does |
| --- | --- |
| `LIMINAL_XIU_STATE=FOLDER` | keeps `window.toml` and `profiles.txt` in that folder, see [Where the settings are](GUIDE.md#where-the-settings-are) |
| `LIMINAL_XIU_BACKEND=vulkan` or `gl` | draws only with Vulkan or only with OpenGL. Otherwise Vulkan is tried first |
| `LIMINAL_XIU_WINDOW=wayland` or `x11` | Linux: which kind of window to open |
| `RUST_LOG=debug` | writes more into the log, which goes to standard error |
| `XIU_PERF=NEW-FILE` | [records](PERF.md) how long the work of this session takes |

`XIU_BENCH_TURNED` and `XIU_SNAPSHOT_CACHE_DIR` are for [measuring without a window](PERF.md#pictures-without-a-window).

What programs in a tab get is in the guide under [What a tab inherits](GUIDE.md#what-a-tab-inherits).
