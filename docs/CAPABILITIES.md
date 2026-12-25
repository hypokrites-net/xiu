# What the terminal understands

This page is for people who write programs for terminals, or who wonder why a program looks different in Xiu. Xiu
follows xterm. It sets `TERM=xterm-256color` and has no terminfo entry of its own.

Bytes are written so: `\E` is ESC, `\a` BEL, `\b` BS, `\t` HT, `\n` LF, `\r` CR. CSI is `\E[`, SS3 is `\EO`, DCS is
`\EP`, OSC is `\E]`, and ST is `\E\`.

## In short

| | |
| --- | --- |
| Colours | 16, 256 and 24-bit, for text, background and underline. The palette and the default colours can be changed and asked for |
| Attributes | bold, faint, italic, blink, inverse, invisible, struck out, overlined; underline single, double, curly, dotted, dashed |
| Screens | main and alternate screen, scrolling region, left and right margins, double-width and double-height lines |
| Editing | insert, delete, erase and repeat, protected cells, copying, filling, erasing and changing of rectangles |
| Character sets | line drawing, national sets, UTF-8 at all times; VT52 mode |
| Keys | xterm's keys, `modifyOtherKeys` 0 to 2, kitty keyboard protocol with all five flags |
| Mouse | modes 9, 1000, 1002 and 1003, in the old form, SGR (1006) and SGR with pixels (1016); wheel as arrow keys (1007) |
| Other | bracketed paste, focus reports, synchronised output (2026), links (OSC 8), prompt marks (OSC 133), title and title stack |
| Not there | pictures (sixel, iTerm2, kitty), notifications, printer, 132 columns, smooth scrolling |

Xiu does not tell programs the title, the clipboard or the text on the screen. They cannot move or resize the window.
On Windows the system's own console stands between a program and Xiu. As in every terminal there, a program can read the
text of its own tab from that console.

## Identity and replies

| Request | Reply |
| --- | --- |
| Primary attributes, `CSI c` | `\E[?62;22c`: a VT220 with colour |
| Secondary attributes, `CSI > c` | `\E[>1;277;0c`, always the same |
| Name and version, `CSI > q` | `\EP>\|liminal-xiu(VERSION)\E\` |
| Status, `CSI 5 n` | `\E[0n` |
| Cursor position, `CSI 6 n` | `\E[ROW;COLUMNR`, counted from the margins in origin mode |
| The same, `CSI ? 6 n` | `\E[?ROW;COLUMN;1R` |
| Capabilities, `DCS + q NAMES ST` | for `TN`, `name`, `Co`, `colors`, `RGB`, `Ss` and `Se`, and for `Ms` while the user allows clipboard writes; refused for others, also for keys |
| Settings, `DCS $ q NAME ST` | for `m`, `r`, `s`, `*x`, `"q` and ` q`; refused for others |
| Modes, `CSI ? N $ p` and `CSI N $ p` | `\E[?N;V$y`, or without `?`. V is 1 set, 2 not set, 3 always set, 4 never set, 0 unknown |
| Text area in pixels, `CSI 14 t` | `\E[4;HEIGHT;WIDTHt` |
| Cell in pixels, `CSI 16 t` | `\E[6;HEIGHT;WIDTHt` |
| Text area in cells, `CSI 18 t` | `\E[8;ROWS;COLUMNSt` |
| Colours, OSC 4, 5 and 10 to 19 with `?` | the colour as `rgb:` |
| Keyboard flags, `CSI ? u` | `\E[?FLAGSu` |
| Checksum of a rectangle, `CSI ... * y` | none. On Windows the system's console answers it, always with `0000` |

## Modes

ANSI modes 4 (insert) and 20 (new line) can be set. So can these private modes:

| Mode | Meaning |
| --- | --- |
| 1, 66 | cursor keys, keypad for applications |
| 2 | off is VT52 mode |
| 5, 6, 7 | inverse screen, origin mode, wrapping |
| 9, 1000, 1002, 1003 | mouse reports |
| 12, 25 | blinking and visible cursor |
| 42 | national character sets |
| 47, 1047, 1048, 1049 | alternate screen, saved cursor |
| 67 | Backspace sends BS |
| 69 | left and right margins |
| 1004 | focus reports |
| 1006, 1016 | form of the mouse reports |
| 1007 | the wheel sends arrow keys on the alternate screen |
| 2004 | bracketed paste |
| 2026 | synchronised output |
| 2027 | several code points as one character |
| 9001 | Win32 input, on Windows only |

Always off are 3, 4, 1005, 1015 and 1034. Always on are 8, 1036 and 1039.

## OSC

| Number | Meaning |
| --- | --- |
| 0, 2 | title. 1, the icon name, is kept and not shown |
| 4, 5, 104, 105 | colours of the palette |
| 10 to 19, 110 to 119 | text, background, cursor and the other default colours |
| 7 | the present folder. Kept, not used |
| 8 | links |
| 9 | only progress, `9;4`. Read, not shown |
| 52 | write to the clipboard, off until the user allows it. Never read |
| 133 | marks `A` to `D` of a prompt, a command and its end |
| 20463 | [keyboard layout and key scan](#keyboard-layout-and-key-scan) |

OSC 52 takes up to 1 MiB, the others 4 KiB.

## Keyboard protocols

`CSI ? u` asks for the kitty flags, `CSI > FLAGS u` puts new ones on a stack, `CSI < N u` takes N off, and
`CSI = FLAGS ; MODE u` sets (1), adds (2) or removes (3) them. Each screen has its own stack, 16 deep. A full reset
empties both, and leaving the alternate screen empties that of the alternate screen.

| Flag | What it does |
| --- | --- |
| 1 | Esc and keys with `Alt` or `Ctrl` come as `CSI code;modifiers u` |
| 2 | a repeat adds `:2` to the modifiers, a release `:3` |
| 4 | adds the shifted key and the key at that place on a US keyboard |
| 8 | every key comes as an escape sequence |
| 16 | adds the text of the key, only together with 8 |

`CSI > 4 ; LEVEL m` sets `modifyOtherKeys`, `CSI > 4 n` switches it off, `CSI ? 4 m` asks for it.

## Keys

`M` is 1, plus 1 for `Shift`, 2 for `Alt`, 4 for `Ctrl`.

| Key | Sends |
| --- | --- |
| arrows, `Home`, `End` | `CSI A B C D H F`, after `\E[?1h` SS3 with the same letter; with modifiers `CSI 1;M` and the letter |
| `Insert`, `Delete`, `PgUp`, `PgDn` | `CSI 2~`, `3~`, `5~`, `6~`; with modifiers `CSI N;M~` |
| `F1` to `F4` | `SS3 P Q R S`; with modifiers `CSI 1;M` and the letter |
| `F5` to `F12` | `CSI N~` with 15, 17, 18, 19, 20, 21, 23, 24; with modifiers `CSI N;M~` |
| `Backspace` | DEL; with `Ctrl` BS |
| `Shift+Tab` | `CSI Z` |
| `Alt` and a character | ESC and the character |
| paste | in `CSI 200~` and `CSI 201~`, if the program asked for it |

`F13` and above send nothing of their own. `F13` to `F16` pressed alone are keys of Xiu: they press the four symbols at
the top left of the window. The [shortcuts of Xiu](GUIDE.md#the-keyboard) do not reach the program.

With NumLock the keypad sends what is printed on it, also after `\E=`. Without it the digits and the dot are the cursor
keys, and after `\E=` Enter and `+ - * /` send `SS3 M k m j o`. On Linux Xiu does not learn the state of NumLock from
these five, so they send their text there.

## Width of characters

A program and the terminal each count the columns of a text, and the cursor is right only where they agree.

| Xiu runs on | How a tab counts |
| --- | --- |
| Linux | As the C library glibc does, and so as bash and zsh: an accent, a joiner or a variation selector takes no column and joins the character before it. The vowel signs that glibc counts, as in Devanagari, Bengali or Tamil, take one of their own |
| Windows, also in tabs with WSL | As the Windows console, which stands between: a mark, a joiner and a selector take a column of their own, a flag takes four |
| either, after `CSI ? 2027 h` | What people see as one character is one cell: a flag, a keycap, a family or a skin tone takes two columns |

- Characters whose width Unicode leaves open take one column.
- Without mode 2027 an emoji made of several characters is shown as its parts. bash, zsh and PSReadLine count that way
  and never ask for the mode, so a prompt that switches it on puts their cursor in the wrong place.
- A cell keeps up to 16 code points. More marks are dropped, also from copied text.
- A mark at the start of a row belongs to the row above, if that one wrapped. With nothing before it, it stands over a
  blank, and the next character takes its place.
- With wrapping off, a wide character that does not fit the last column is dropped.
- A byte that is not UTF-8 is shown as U+FFFD, once for each broken sequence. A single byte from 80 to 9F is a control
  and shows nothing.
- What no font has is an empty box, and is copied as it came.

Shell and terminal cannot agree everywhere:

- A symbol that Unicode made wide after the system's glibc was built, such as `☰` with glibc 2.39, takes two columns
  here and one for the shell.
- In a WSL tab the shell counts like Linux and the console between like Windows, so accents that are written as marks can
  move the cursor away from its place.
- zsh and the Windows console fill the last column with a space when a wide character does not fit there. It is copied
  like any space.
- zsh writes a mark as `<0301>` unless `setopt combining_chars` is set.
- The PSReadLine of Windows PowerShell 5.1 counts two columns for symbols such as `│`, `❤` and `☺`, where the console has
  one. The cursor then stands too far to the right.

## Good to know

- `CSI 3 J` clears the history, a full reset keeps it.
- `rep`, scrolling by several rows, inserting and deleting rows and filling rectangles share a budget: 16 cells for each
  byte sent, and up to one screen saved up. A program that sends almost nothing else can get less than it asked for.
- 132 columns are not there; the size of the window counts.
- Protection holds against the selective erase commands, not against ordinary erasing.
- Copying a rectangle ignores the page numbers.
- Every character is drawn in its own cells. The joined signs of programming fonts, for example for `!=`, are not used.
- Italic and bold use the font's own faces. Bold does not change the colour.

## In the order of vttest

[vttest](https://invisible-island.net/vttest/) is the usual test for terminals. This is what Xiu does in its groups,
where it is not plain from the tables above.

| Group | What Xiu does |
| --- | --- |
| Cursor movement | A character in the last column leaves the wrap pending, and asking for the position does not end it. In origin mode positions are counted from the margins |
| Screen | `ESC D` and `ESC M` scroll only between the margins. New rows take the background colour and nothing else. With left and right margins (`CSI ? 69 h`) wrapping, scrolling, inserting and deleting stay between them, and nothing of that goes to the history. There are no 132 columns |
| Character sets | `ESC 7` and `ESC 8` keep the sets. After `CSI ? 42 h` the national sets of xterm are there: British, Dutch, Finnish, French, French Canadian, German, Italian, Norwegian and Danish, Spanish, Swedish, Swiss |
| Double size | `ESC # 3`, `4`, `5` and `6` set the size of a row. It has half the columns then. A double row keeps its size in the history and is never wrapped anew. Clearing it makes it single again |
| Keyboard | As [above](#keys). The lamps of the keyboard are not there |
| Reports | `ENQ` and requests for other attributes than the primary and secondary get no reply |
| VT52 | `CSI ? 2 l` starts it, `ESC <` ends it. `ESC Z` answers `ESC / Z`. The commands for a printer are not there |
| Reset | A soft reset keeps the text and the cursor's place. A full reset clears both screens. Both take back margins and attributes and keep the history |
| Editing | Protection (`CSI 1 " q`, `ESC V`) holds against `CSI ? J`, `CSI ? K` and `CSI $ {`. Rectangles are counted from 1, both edges included, and cut at the margins in origin mode. A wide character that an edge cuts is cleared whole. Changing attributes (`CSI $ r`, `CSI $ t`) takes bold, underline, blink, inverse and invisible, and goes from start to end like text, or after `CSI 2 * x` as a rectangle |

## Keyboard layout and key scan

A shell can ask Xiu to show what a key sends, or to try another keyboard layout. The request is
`ESC ] 20463 ; xiu-keyboard ; 1 ; REQUEST ST`.

| Request | What it does |
| --- | --- |
| `list`, `get` | tells the layouts, the present one |
| `test;NAME` | tries a layout: `Enter` keeps it, another key or ten seconds bring the old one back |
| `set;NAME` | chooses a layout |
| `confirm` | asks to keep the layout that is being tried |
| `scan` | reports each key instead of typing it, until `q` is pressed twice, `Ctrl+C`, or 30 seconds without `keep` or `renew` |
| `keep`, `renew` | go on for another 30 seconds, without and with a reply |
| `off` | ends a scan or a trial, without a reply |

The window asks the user before a scan, a trial, a choice or a confirmation, for 30 seconds at most. A program cannot
answer that question. Replies are lines of ASCII: `#xiu-keyboard-v1 KIND KEY MESSAGE` and `\r`, where `KEY` and `MESSAGE`
are written in hexadecimal and an empty `KEY` is `-`. `shell/xiu-keyboard.zeta` is an example for the shell zeta.

## When another computer does not know the name

`TERM` goes along when you log in to another computer, and the programs there look the name up in their own terminfo.
Where `xterm-256color` is missing they say `unknown terminal type` or `Error opening terminal`, or they draw wrongly.

- **At once:** type `export TERM=xterm` there. Almost every system knows this older name. The keys are the same, and
  programs use 8 colours.
- **For good:** install the system's package with terminal descriptions, or copy the entry from a Linux computer that
  has it. In a WSL tab this works on Windows too. `infocmp` prints the entry, and `tic` keeps it over there, in
  `~/.terminfo` for your account, or for the whole system if you are root. Then log in again:

  ```sh
  infocmp -x xterm-256color | ssh USER@HOST tic -x -
  ```

  If the other computer has no `tic`, stay with `TERM=xterm`.
- **Backspace prints `^?`:** type `stty erase '^?'` there. Xiu sends DEL for Backspace. Some systems expect BS, `^H`.

## Output probes

Each row is one capability of `xterm-256color` with example bytes and what they do. The tests of Xiu read this table.

| Name | Bytes | Effect |
| --- | --- | --- |
| bel | \a | Bell |
| cr | \r | To column one |
| cub1 | \b | Left one, stops at the edge |
| cud1 | \n | Line feed, scrolls at the bottom margin |
| ind | \n | The same line feed |
| nel | \EE | Line feed, then column one |
| ri | \EM | Up one, scrolls down at the top margin |
| ht | \t | To the next tab stop |
| cbt | \E[Z | To the previous tab stop |
| hts | \EH | Set a tab stop here |
| tbc | \E[3g | Clear all tab stops |
| home | \E[H | First row and column |
| cup | \E[4;6H | Row 4, column 6 |
| hpa | \E[6G | Column 6 |
| vpa | \E[4d | Row 4, counted from the margin in origin mode |
| cub | \E[2D | Left two |
| cuf | \E[2C | Right two |
| cuf1 | \E[C | Right one |
| cuu | \E[2A | Up two |
| cuu1 | \E[A | Up one |
| cud | \E[2B | Down two |
| sc | \E7 | Save the cursor with its colours and origin mode |
| rc | \E8 | Restore the cursor of this screen |
| csr | \E[2;4r | Set the top and bottom margins, go home |
| indn | \E[2S | Scroll up two |
| rin | \E[2T | Scroll down two |
| clear | \E[H\E[2J | Home and clear the screen. Its rows stay in the history |
| ed | \E[J | Erase from the cursor to the end of the screen |
| el | \E[K | Erase from the cursor to the end of the line |
| el1 | \E[1K | Erase from the start of the line to the cursor |
| E3 | \E[3J | Clear the history and the selection only |
| ech | \E[2X | Erase two cells, move nothing |
| ich | \E[2@ | Insert two blanks |
| dch | \E[2P | Delete two characters |
| dch1 | \E[P | Delete one character |
| il | \E[2L | Insert two lines |
| il1 | \E[L | Insert one line |
| dl | \E[2M | Delete two lines |
| dl1 | \E[M | Delete one line |
| rep | x\E[2b | Print a character, then repeat it |
| smacs | \E(0 | Line-drawing characters |
| rmacs | \E(B | ASCII again |
| bold | \E[1m | Bold |
| dim | \E[2m | Faint |
| sitm | \E[3m | Italic |
| ritm | \E[23m | Italic off |
| smul | \E[4m | Underline |
| rmul | \E[24m | Underline off |
| blink | \E[5m | Blink |
| rev | \E[7m | Inverse |
| smso | \E[7m | Standout, as inverse |
| rmso | \E[27m | Inverse off |
| invis | \E[8m | Invisible |
| smxx | \E[9m | Struck out |
| rmxx | \E[29m | Struck out off |
| sgr | \E(0\E[0;1;2;4;7;5;8m | Several attributes at once. Protection has no effect here |
| sgr0 | \E(B\E[m | ASCII and all attributes off. A link stays |
| setaf | \E[38;5;123m | Text colour from 256 |
| setab | \E[48;5;123m | Background colour from 256 |
| op | \E[39;49m | Default colours |
| initc | \E]4;2;rgb:FF/00/7F\E\ | Change colour 2 of the palette |
| oc | \E]104\a | Palette as at the start |
| Cs | \E]12;#123456\a | Cursor colour |
| Cr | \E]112\a | Cursor colour as at the start |
| Ms | \E]52;c;eA==\a | Write to the clipboard, if the user has allowed it |
| civis | \E[?25l | Hide the cursor |
| cnorm | \E[?12l\E[?25h | Show the cursor, steady |
| cvvis | \E[?12;25h | Show the cursor, blinking |
| Ss | \E[5 q | Cursor shape: 0 default, 1 and 2 block, 3 and 4 underline, 5 and 6 bar; odd numbers blink |
| Se | \E[2 q | Steady block |
| flash | \E[?5h\E[?5l | Inverse screen and back; the caller waits between |
| smam | \E[?7h | Wrap at the edge |
| rmam | \E[?7l | Do not wrap |
| smir | \E[4h | Insert mode |
| rmir | \E[4l | Replace mode |
| smkx | \E[?1h\E= | Cursor keys and keypad for applications |
| rmkx | \E[?1l\E> | Normal cursor keys and keypad |
| smcup | \E[?1049h\E[22;0;0t | Save the cursor, go to a cleared second screen, save the title |
| rmcup | \E[?1049l\E[23;0;0t | Back to the first screen, cursor and title restored |
| is2 | \E[!p\E[?3;4l\E[4l\E> | Soft reset. Column width and smooth scrolling are ignored |
| rs2 | \E[!p\E[?3;4l\E[4l\E> | The same soft reset, the text stays |
| rs1 | \Ec\E]104\a | Full reset: clears both screens, keeps the history, resets the palette |
| BE | \E[?2004h | Bracketed paste on |
| BD | \E[?2004l | Bracketed paste off |
| fe | \E[?1004h | Reports of focus on |
| fd | \E[?1004l | Reports of focus off |
| XM | \E[?1006;1000h | Mouse press and release on, SGR form |
| u7 | \E[6n | Asks for the cursor position |
| u9 | \E[c | Asks for the primary attributes |
| RV | \E[>c | Asks for the secondary attributes |
| XR | \E[>0q | Asks for name and version |
| XTGETTCAP | \EP+q544e;436f;636f6c6f7273;524742\E\ | Asks for four capabilities by name |
| mgc | \E[?69l | Left and right margins off |
| smglp | \E[?69h\E[2s | Left margin 2, go home |
| smgrp | \E[?69h\E[;6s | Right margin 6, go home |
| smglr | \E[?69h\E[2;6s | Both margins, go home. While these margins are off, `CSI s` saves the cursor |

## Unsupported probes

None of these changes the screen. **Silent** means that nothing at all happens. **Count** means that Xiu counts the
request as unknown, without keeping its text. **Read** means that a wish to read the clipboard was refused. Otherwise
the reply is shown. The tests of Xiu read this table too.

| Name | Bytes | Result | Why |
| --- | --- | --- | --- |
| mc0 | \E[i | Count | No printer |
| mc4 | \E[4i | Count | No printer |
| mc5 | \E[5i | Count | No printer |
| meml | \El | Count | No memory lock |
| memu | \Em | Count | No memory lock |
| smm | \E[?1034h | Silent | No eight-bit Meta |
| rmm | \E[?1034l | Silent | Alt sends ESC |
| fixed-reset | \E[?3;4;1005;1015;1034;9001h | Silent | 132 columns, smooth scrolling, UTF-8 and urxvt mouse, Meta; Win32 input except on ConPTY |
| fixed-set | \E[?8;1036;1039l | Silent | Key repeat and ESC for Alt stay on |
| unknown-ANSI | \E[99h | Count | ANSI modes other than 4 and 20 |
| unknown-DEC | \E[?9999h | Count | Unknown private mode |
| modifyOtherKeys | \E[>4;2m | Silent | Supported, levels 0 to 2. It changes keys, not the screen |
| ENQ | \005 | Silent | Byte 05, no answerback |
| checksum | \E[1;1;1;1;5;16*y | Count | It would tell what stands on the screen |
| encoding | \E%@ | Count | UTF-8 stays on |
| move | \E[3;5;6t | Silent | Programs cannot move the window |
| resize | \E[8;20;40t | Silent | Programs cannot resize the window |
| icon-report | \E[20t | Silent | The icon name is not told |
| title-report | \E[21t | Silent | The title is not told |
| icon | \E]1;test\a | Silent | Kept, not shown |
| notification | \E]9;test\a | Silent | No notifications. Progress (`9;4`) is read and not shown |
| notify | \E]777;test\a | Silent | No notifications |
| iTerm2 | \E]1337;test\a | Silent | No pictures |
| objects | \E]20462;test\a | Count | Reserved |
| clipboard | \E]52;c;?\a | Read | Programs cannot read the clipboard |
| sixel | \EPqABC\E\ | Count | No pictures |
| APC | \E_Gtest\E\ | Silent | No kitty graphics |
| unknown-SGR | \E[999m | Silent | Unknown attribute |
| unknown-cap | \EP+q637570\E\ | \EP0+r\E\ | Unknown capability |
| malformed-cap | \EP+qZ\E\ | \EP0+r\E\ | Invalid name |
| unknown-status | \EP$qz\E\ | \EP0$r\E\ | Unknown status request |

## How it is tested

`crates/xiu-term/tests` has tests that feed bytes to the terminal, whole and one by one, and compare the screen, the
replies and the encoded keys. They follow the groups of vttest with examples of their own. vttest itself was not yet
run by hand.

```sh
cargo test --locked -p xiu-term
```
