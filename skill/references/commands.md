# Xiu commands and answers

[Check permission first](guide.md#who-may-change-a-window). These examples
are independent. Use only the one the person requested. Names, PIDs,
adapters and output names are illustrative. **Silent** means no
answer text and exit 0. A request can succeed before a session starts or
a person confirms a close.

- For a running window, see [client options](#client-options),
  [tabs and sessions](#tabs-and-sessions), [display](#display) and [profiles](#profiles).
- For `liminal-xiu`, see [starting Xiu](#starting-xiu), [snapshots](#snapshots)
  and [performance](#performance).
- If a call fails, see [reading errors](#reading-errors).

## Client options

Use `xiu` followed by `[--window PID] COMMAND`. Brackets mark optional
parts, vertical bars separate choices and angle brackets mark arguments.
Quote a value with spaces as one shell argument.

| Example | Answer |
| --- | --- |
| `xiu --help` or `xiu -h` | Prints `usage: xiu [--window PID] COMMAND` and the client's command list, even without a window. |
| `xiu --window 4216 backend` | Asks just that window. For example, `Vulkan · Example GPU`. |
| `xiu backend` | Prints the renderer and, if known, adapter, e.g. `Vulkan · Example GPU`. |
| `xiu version` or `xiu --version` | Prints the client version after **xiu** and, if a window answers, its version after **Liminal 修**. With no PID and no window the local line alone succeeds. |
| `xiu help` | Prints the window's list. It includes local Root actions that the client cannot call. Use `xiu --help` to check what the client can send. |
| `xiu help scheme list` | `scheme list  lists the available schemes`. The form is `help [command]`. |
| `xiu scheme list --help` | Same description. A command followed by `--help` or `-h` still goes to the window with that command's permission checks. |

## Tabs and sessions

The console is number **0**. Tabs start at **1** and are numbered by
their current positions. Root is a separate command line. In Root,
`tab 0` selects the console. The console cannot be closed as a tab.

| Example | Answer |
| --- | --- |
| `xiu console` | Silent. Shows the window's own terminal, behind λ. |
| `xiu root` | Silent. Opens Xiu's command line. |
| `xiu tab` or `xiu tab list` | Lists the console as 0, then tabs such as `1  Build  shell://  running`. With no tabs, `no tabs` follows the console. |
| `xiu tab 2` | Silent. Selects the second tab and reveals its text if hidden. |
| `xiu tab next` | Silent. Goes to the next child tab, wrapping at the end. |
| `xiu tab prev` | Silent. Goes to the previous child tab, wrapping at the start. |
| `xiu tab new` | Silent. Opens a tab with the start page or the default profile, according to the new-tab setting. |
| `xiu tab new shell://` | Silent. Requests a new local shell tab. |
| `xiu open shell://` | Silent. The same request as `tab new shell://`. |
| `xiu tab rename 2 "Build output"` | Silent. The second tab keeps this caption even when the program changes its title. |
| `xiu title "Running tests"` | Silent. Sets the inherited tab's title or, without that target, the active title. A new program title can replace it. |
| `xiu tab close 2` | Silent. Requests closure of tab 2. Leave any confirmation to the person. |
| `xiu tab close` | Silent. Targets the window's selected tab, which can differ from the caller's tab. Check the target before any close. |

Use `wsl://` for WSL on Windows. Connect to `ssh://user@host[:port]` or
`telnet://host[:port]` only on explicit request. Telnet is unencrypted.
The client cannot open web, file or folder viewers. The two URL forms
share a limit of eight accepted openings per minute per window. A window
holds at most 64 tabs. Check `xiu tab` for `failed start` or `ended`.

| Example | Answer |
| --- | --- |
| `xiu new-tabs` | Shows the new-tab setting, initially `new-tabs: page`. |
| `xiu new-tabs default` | `new-tabs: default`. Opens the default profile directly in future new tabs. Use `xiu new-tabs page` to restore the start page. |
| `xiu recent` | Reports a count such as `recent: on (3 kept)` or `recent: off`. It does not list addresses. |
| `xiu recent on` | Keeps up to ten recent sessions for the start page. Sessions opened by the client are excluded. |
| `xiu recent clear` | Forgets the list without changing whether new entries are kept. `xiu recent off` forgets the list and stops keeping entries. |

## Display

| Form | Example | Answer |
| --- | --- | --- |
| `overlay [on\|off\|toggle]` | `xiu overlay on` | `overlay: on`. Omit the argument to toggle. |
| `scheme list` | `xiu scheme list` | Lists `none`, `ball` and `mystify` in a standard build. A star marks the window choice, for example `* none     (default)`. |
| `scheme set NAME\|none` | `xiu scheme set ball` | `scheme: ball` with animation enabled. The native window saves this choice. |
| `mystify [on\|off]` | `xiu mystify off` | `mystify: off`. This pauses animation for the chosen scheme. Omit the argument to switch it. |
| `times on\|off` | `xiu times on` | Silent. Shows when terminal rows arrived. |
| `scene reset` | `xiu scene reset` | Silent. Returns turned text to its flat position. |
| `row` | `xiu row` | Shows the plug-ins, position and colours, e.g. `row: time host (at: bottom, colours: classic)`. |
| `row set NAME...\|none` | `xiu row set time host` | Sets the plug-ins in order and prints the row settings. Choose each of `load`, `gpu`, `date`, `time`, `host` at most once. `xiu row set none` removes them. |
| `row colours classic\|vivid` | `xiu row colours vivid` | Changes the tab row colours and prints the row settings. |
| `row at bottom\|top` | `xiu row at top` | Moves the row below the top strip and prints its settings. |
| `opacity [30-100]` | `xiu opacity` | Shows the window setting, e.g. `opacity: 100 % (cells: off, blur: off)`. Supply a percentage as a whole number to set it. 100 is solid. |
| `opacity cells on\|off` | `xiu opacity cells on` | Applies transparency to coloured cells too and prints the settings. |
| `opacity blur on\|off` | `xiu opacity blur on` | Requests blur behind the window. The answer includes any system limitations. |
| `right-click [menu\|program]` | `xiu right-click menu` | `right-click: menu`. Gives the click to the menu while a program takes the mouse. `xiu right-click` shows the choice. |
| `frames [on\|off]` | `xiu frames on` | `frames: on`. Shows the frames of the last second and the median time to make one in the first line of the window. `xiu frames` shows the choice and changes nothing. |

Bare `scheme` is a local Root shortcut. Use `xiu scheme list` from a shell.

## Profiles

Profiles are saved settings. Only inspect profiles within the request.
Names, URLs, folders, programs and arguments can be private. Do not
reproduce sensitive values in a report.

| Form | Example | Answer |
| --- | --- | --- |
| `profile` | `xiu profile --help` | Shows the available verbs. Bare `xiu profile` prints usage and exits with 2. |
| `profile list` | `xiu profile list` | With built-in settings, `default (default)  shell://` followed by `Startup tabs  none`. |
| `profile show <name>` | `xiu profile show default` | Lines beginning `name default`, `url shell://`, `program -` and the remaining settings on a fresh installation. |
| `profile new <name> [<url>]` | `xiu profile new work shell://` | `Profile created`. Omitting the URL selects `shell://`. No tab opens. |
| `profile set <name> <field> <value>` | `xiu profile set work size 18` | `Profile updated` for an existing profile. |
| `profile delete <name>` | `xiu profile delete work` | `Profile deleted` if it is neither the default nor in the startup list. |

`xiu help profile set` prints the fields, limits and argument quoting rules.

- Session fields are `name`, `url`, `program`, `args` and `folder`. For a
  `shell://` program use a full path or a name found on `PATH`. Changing
  a launch can require [a decision in the window](guide.md#who-may-change-a-window).
- Use `layout`, `scheme` (palette `amber` or `ice`, or a window scheme),
  `scrollback` (0–10000 rows) and `bell` (`on` or `off`).
- Text settings are `font` (family name), `size` (8–64 px), `line-height`
  (100–200 percent or 1.00–2.00), `letter-spacing` (0–16 px) and `padding`
  (0–64 px). Profile `opacity` (30–100 percent) overrides the window
  setting while that profile's tab is in front.
- `default on` chooses the default. One `startup` list applies to the
  whole window. It takes comma-separated names in order, including repeats.
  For example, `xiu profile set work startup work,default`
  returns `Profile updated` if both exist and no confirmation is needed.
- `-` resets `program`, `args`, `folder`, `scheme`, `startup`, `font`,
  `size` or `opacity`. Clearing a custom program also clears its arguments.

## Starting Xiu

On Windows, start a release build in a way that makes the calling shell
wait, especially in Classic mode where both would read the keyboard.

| Example | Answer |
| --- | --- |
| `liminal-xiu` | With the initial settings, opens a window with the shell hidden and the start page in tab 1. A startup list opens its profiles in order with text visible. |
| `liminal-xiu --no-animation` | Opens the window without background motion. Also works in snapshots. |
| `liminal-xiu --page crates/xiu-draw/tests/fixtures/pages/page-long.html` | From the repository root, opens a sample local page in tab 1. May be combined with `--no-animation`. |
| `liminal-xiu --classic` | Announces Classic mode and draws as text in the current terminal. Use this switch alone. |
| `liminal-xiu --version` or `liminal-xiu -V` | Prints **liminal-xiu** followed by the build version and exits. |
| `liminal-xiu --help` or `liminal-xiu -h` | Prints version, usage, controls, environment and performance help and exits. |

## Snapshots

`--snapshot FILE.png` draws off-screen. Use a fresh output name unless
the person asked to overwrite that exact file. Each successful example
writes its PNG and reports the file, dimensions, renderer and adapter.
The last column describes the resulting picture or additional answer.

| Switch | Example | Result |
| --- | --- | --- |
| `--snapshot FILE.png` | `liminal-xiu --snapshot plain.png` | `wrote plain.png (960x540, Vulkan on Example GPU)`. Text is hidden. |
| `--size WxH` | `liminal-xiu --snapshot wide.png --size 1280x720` | 1280 by 720 pixels. Each side takes 1–8192. |
| `--scale S` | `liminal-xiu --snapshot large.png --scale 2` | Controls at twice normal scale within the same dimensions. Range 0.5–4, default 1. |
| `--time T` | `liminal-xiu --snapshot frame.png --time 3 --overlay --type "scheme set ball"` | Draws the ball scheme three seconds in. Range 0–86400 seconds, default 2. |
| `--overlay` | `liminal-xiu --snapshot prompt.png --overlay` | Visible prompt and red circle. |
| `--type TEXT` | `liminal-xiu --snapshot lines.png --overlay --type "echo Ready" --type version` | The built-in prompt shows `Ready` and the version. Each occurrence submits one line. |
| `--maximised` | `liminal-xiu --snapshot full.png --maximised` | Two offset squares indicate restore. |
| `--hover circle\|triangle\|square\|x` | `liminal-xiu --snapshot over.png --hover square` | Draws the pointer hover state on the square. |
| `--page FILE.html` | `liminal-xiu --snapshot page.png --page crates/xiu-draw/tests/fixtures/pages/page-long.html` | Shows the local page from the top. |
| `--scroll Y` | `liminal-xiu --snapshot lower.png --page crates/xiu-draw/tests/fixtures/pages/page-long.html --scroll 300` | Page scrolled down 300 CSS pixels, clamped to its bounds. Requires a page and a snapshot. |
| `--bench SECONDS` | `liminal-xiu --snapshot bench.png --bench 1` | Prints the file result followed by frame counts and timings for a one-second workload. Range 0.1–600 seconds. |

## Performance

Use only for a requested measurement. `perf run` writes a new trace,
adding a number if needed. `XIU_PERF` can select a new trace file.
For `summary` and `check`, use the file name printed by `perf run`.

| Example | Answer |
| --- | --- |
| `liminal-xiu perf run echo` | Prints the new trace path, e.g. `xiu-echo.json`, and a summary table. |
| `liminal-xiu perf summary xiu-echo.json` | Prints a table from that trace. |
| `liminal-xiu perf check xiu-echo.json` | Prints a verdict such as `PASS echo (1 runs)` with timings and limits. Accepts several trace files. |
| `liminal-xiu perf check --run` | Runs the checked workloads and reports `PASS` or `FAIL` with measurements. |
| `liminal-xiu perf check --calibrate` | On Linux, reports load, timing spread and proposed limits or why calibration failed. |

`perf run` accepts `echo`, `echo-busy`, `fullscreen`, `dense`, `search`,
`switch`, `resize`, `scroll`, `cat` or `paste`. The last three are for
traces and summaries. The two measurement switches require a release build.

## Reading errors

Check the **exit code** even if there was output. These codes are for `xiu`.
Read the reason on standard error if given. Some refusals have no text.

| Exit | Example or meaning | Response |
| --- | --- | --- |
| 0 | Done, sometimes silent. | Check the requested result before reporting it. |
| 1 | Failed, e.g. `tab unknown` for a stale tab ID. | Report the failure. |
| 2 | `xiu: choose --window PID from [4216, 7352]` | Several windows answered. Use only the identified target. If unclear, stop. |
| 2 | `usage: xiu [--window PID] COMMAND (see xiu --help)` | Missing or unknown command. Check `xiu --help`. Wrong arguments can produce a more specific usage line. |
| 3 | `xiu: no Xiu window answered` | No reachable window. A busy or lost connection can also return 3. Never repeat a change whose outcome is uncertain. |
| 4 | Refused, e.g. `A local viewer gesture is required` or `The window asks first whether a profile may start this. Answer there` | Report it and stop. Never work around it or answer for the person. |

`liminal-xiu` uses exit 64 for a display argument error. Check the
switch combinations in `liminal-xiu --help`.
