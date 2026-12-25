# What is checked before 1.0.0

`xiu-package evidence` reads this table; [docs/RELEASE.md](../../../../docs/RELEASE.md#evidence) says how it is used. `both` means a record of its own on Linux and on Windows. Allowed omissions are the exact names of tests or parts, separated by spaces.

| ID | System | Kind | Allowed omissions | Required observation |
| --- | --- | --- | --- | --- |
| `tests` | both | tests | reflow::tests::measure_history_resize fonts::tests::face_identity_16_mib_bench a_shell_has_its_size_and_utf8_input_and_its_exit_code_is_told a_new_size_reaches_the_shell_as_sigwinch a_close_hangs_up_the_shell_and_what_runs_in_it ctrl_c_ends_the_job_and_leaves_the_shell | Run the full workspace test suite with the locked graph. The named omissions are timing probes and the Linux pty tests that start a shell. |
| `clippy` | both | clippy | | Run Clippy for all workspace targets with warnings denied. |
| `performance` | both | performance | | Run the seven headless workloads three times with the release build and require the native performance gate to pass. |
| `page-set` | both | page-set | | Check all 40 display lists and the pixels at all three scales with the copied page renderer, with a graphics adapter and without blessing references. |
| `vt` | both | check-by-hand | | Run interactive vttest on the groups that docs/CAPABILITIES.md describes and confirm screen, cursor, replies and documented deviations. |
| `terminfo` | both | check-by-hand | | Compare the relied-on terminfo strings with actual input and output bytes for cursor and keypad modes, function keys, Backspace and modifiers, and verify the documented fallback on a host without the entry. |
| `unicode` | both | check-by-hand | | In a live shell editor compare widths, cursor, wrap, erase, selection and copied bytes for split UTF-8, combining marks, ambiguous widths, flags, variation selectors and ZWJ emoji in default and DEC 2027 modes, including the last column and a missing glyph. |
| `colours` | both | check-by-hand | | Compare known RGB, indexed, inverse and reset cells in the final window and at each Classic colour depth. Confirm cursor and selection contrast after a palette change. |
| `history` | both | check-by-hand | | Fill several tabs past the shared history limit, including a quiet tab, and verify find, viewport and selection after eviction. |
| `paste` | both | check-by-hand | | Deny the clipboard, offer program-written multiline text and interrupt a queued paste across reconnect. Verify consent applies to the original contents and visible tab alone. |
| `pointer` | both | check-by-hand | | Drop a file from the desktop file manager into a shell tab and drag the selection past its edge. Verify shell quoting, selection to the nearest cell and controllable scrolling. |
| `resize` | both | check-by-hand | | Rapidly shrink and grow live tabs with wide text, busy output and typed input, including a hidden tab. Verify the child size, cursor and final frame agree. |
| `ime-windows` | windows-x86_64 | check-by-hand | | Compose CJK with a live Windows IME while changing DPI and switching tabs. Check the candidate position beside a wide caret, cancellation and exactly one delivered commit with preedit kept private. |
| `ime-x11` | linux-x86_64 | check-by-hand | | Repeat the CJK composition, DPI and focus sequence on X11. Check candidate placement, cancellation and exactly one commit with preedit kept private. |
| `ime-wayland` | linux-x86_64 | check-by-hand | | Repeat the CJK composition, DPI and focus sequence on native Wayland. Check candidate placement, cancellation and exactly one commit with preedit kept private. |
| `fonts` | both | check-by-hand | | Render installed icon, symbol and emoji families and confirm fallback glyphs fit the grid without clipping or advancing extra cells. |
| `profiles` | both | check-by-hand | | Start with old and malformed preferences, a missing font or executable and one failing startup tab. Confirm documented defaults, precedence, recovery and retention of unreadable data. |
| `zeta` | both | check-by-hand | | Run a live zeta with the keyboard bridge, including a foreground child and a timeout. Confirm only the foreground editor acknowledges bindings, edits and redraws correctly after return. |
| `bash` | both | check-by-hand | | Exercise live bash/readline without hooks, including versions and colourful or multiline prompts, editing, completion, history, Unicode, paste, interrupt and resize. Verify older output stays and exact-width commands copy separately from output. |
| `pwsh` | both | check-by-hand | | Exercise PowerShell 7 with PSReadLine, including prediction and list view, Unicode edits, completion, history, paste and interrupt. Confirm the message when pwsh is absent. |
| `full-screen` | both | check-by-hand | | Run a full-screen monitor such as htop or btop. Check the alternate screen, colours, widths, resizing, input, a normal end and a crash. Verify the prompt is recoverable. |
| `narrator` | windows-x86_64 | check-by-hand | | Navigate tabs, menus and fields with Narrator. Select text and place the caret from the reader, checking character positions and reported focus. |
| `nvda` | windows-x86_64 | check-by-hand | | Navigate tabs, menus and fields with NVDA. Select text and place the caret from the reader, checking character positions and reported focus. |
| `orca-x11` | linux-x86_64 | check-by-hand | | Use Orca over a live AT-SPI bus on X11. Confirm navigation, focus, action, text, caret, selection and character locations. |
| `orca-wayland` | linux-x86_64 | check-by-hand | | Use Orca over a live AT-SPI bus on native Wayland. Confirm navigation, focus, action, text, caret and selection with screen coordinates unavailable. |
| `visual-access` | both | check-by-hand | | Operate the window by keyboard with high contrast and reduced motion, including native Wayland on Linux. Verify visible focus, legible text, cursor blink policy, no decorative motion or flashing and background bell attention. |
| `device-recovery` | both | check-by-hand | | Reset the driver, remove an adapter or lose a surface with Xiu open. Confirm recovery or an explicit failure and no replay of input. |
| `console-recovery` | windows-x86_64 | check-by-hand | | Lose a console host under a live tab and confirm the other tabs survive, the failed session is identified and restart sends no old input. |
| `classic-recovery` | both | check-by-hand | | Close Classic's host console, including Ctrl+Break on Windows, and confirm a surviving host regains its modes with no input replay. |
| `display-performance` | both | check-by-hand | | Run the display workloads on each supported graphics backend, including slow hardware. Record visible echo and missed frames against reviewed native baselines, calibrating the Linux headless limits against real runs there. |
| `page-boundary` | both | check-by-hand | | Open local pages with supported images and fonts and then rejected or excessive content on a real desktop. Observe bounded loading, a reported refusal and a usable terminal after it. |
| `page-controls` | both | check-by-hand | | On a real desktop exercise page scrolling, focus, pointer, touch, fields and local navigation with keyboard and a screen reader. Verify links stay within the documented boundary and limitations in selection, clipboard, composition, labels, field text and bar are accounted for. |
| `page-renderer` | both | check-by-hand | | Review the copied page renderer against docs/PAGES.md and any changed reference pictures. Observe the described behaviour or a reviewed reason for each difference. |
| `demo-display` | both | check-by-hand | | Run the opt-in schemes on a slow graphics device and change monitors, tabs and hosts. Verify readable text against the live background, bounded frame cost, no hidden or reduced-motion work and a plain background after GPU rejection. |
| `release-notices` | both | check-by-hand | | Review the notices of the candidate. Confirm that the programs were built with the release of Rust that they name, that no licence text is missing and that every licence is in the list of deny.toml. |
| `release-signature` | both | check-by-hand | | Compare the SHA-256 sums that are published with those of the candidate. If the programs are signed, verify that the signature names the publisher. |
| `windows-install` | windows-x86_64 | installer | | On a real unprivileged profile install and upgrade. Confirm Start menu, Installed apps, registry and Run box resolve to the candidate and launch it. |
| `windows-undo` | windows-x86_64 | installer | | Roll back an upgrade then uninstall from Windows Settings. Verify launch resolves to the older build after rollback, entries disappear on uninstall and user state stays. |
| `linux-install` | linux-x86_64 | installer | | Install and upgrade the staged tree on a real Linux desktop. Confirm the menu entry and icon appear and launch the candidate. |
| `linux-undo` | linux-x86_64 | installer | | Roll back and remove the staged tree. Verify the previous build launches after rollback, the menu entry and icon go away after removal, and user state and changed files stay. |
