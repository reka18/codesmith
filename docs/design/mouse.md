# Design: the mouse in the terminal UI

Status: **proposed**, for Ray's approval before any code
([D22](../../DECISIONLOG.md#d22)). Nothing here is built.

## Why

Ray, 2026-11-27: "My mouse can select text and I can press buttons in the
terminal to expand content." Today CodeSmith never turns on mouse
reporting, so the terminal selects natively but nothing in the UI can be
clicked, and the wheel sends arrow keys in most terminals (which step
through the prompt history).

The 2026-11-20 rule ("the mouse only copies and pastes") was there because
an app that takes the mouse breaks the terminal's own selection. This
design answers that by drawing the selection inside CodeSmith and copying
it itself. Every key stays: the mouse adds a way in, it never becomes the
only way.

## What the code does today

- `ratatui::init()` enters the alternate screen; `tui/mod.rs` adds
  bracketed paste and focus events, and turns them off again around
  `$EDITOR`, Ctrl+Z, hand-offs, relaunches and exit (five places).
- The input thread (`spawn_input`) drops `Event::Mouse`.
- `view::draw_main` lays the screen out as header, transcript, input and
  status rows (plus the tab strip, the docked diff viewer, popups, dialogs
  and toasts). The transcript is `layout_tail`'s `Vec<Line>`, cut to the
  rows in view by `app.scroll` (rows up from the bottom). Nothing records
  which content a screen row came from, except `group_rows` and
  `message_marks`, which re-run the layout.
- Copying goes through `app.clipboard` and `term::copy` (OSC 52), wrapped
  in tmux's DCS passthrough when `TMUX` is set.

## Turning it on and off

- **`tui.mouse`** (default `true`): `false` never turns on reporting, and
  everything works as it does today.
- **`/mouse`** turns reporting off or on for this run, with a toast
  ("Mouse off: the terminal selects natively. /mouse turns it back on.").
  It's also a keymap command, `tui.mouse.toggle`, unbound by default.
- **The modes:** CodeSmith writes its own sequences, not crossterm's
  `EnableMouseCapture`, which also asks for every motion (`?1003`) and the
  old urxvt encoding (`?1015`):
  - `?1000h ?1002h ?1006h`: clicks, drags and the wheel, SGR-encoded (so
    columns past 223 work);
  - plus `?1003h` (all motion) only while hover is on.
- **One place turns the modes on and off** (`term::Modes`), used by every
  path that now toggles bracketed paste: `$EDITOR`, Ctrl+Z, hand-off,
  relaunch, exit, and a panic hook, so a crash doesn't leave the terminal
  printing escape codes on every move. The pairing dialog (`/mobile`)
  turns them off while it runs, since P1 says the mouse is never captured
  there.
- **Shift-drag** (Option-drag in iTerm2, see the table) still selects
  natively in most terminals, without turning anything off.

## What a click does

A click acts on release, and only when the release lands on the same
target as the press. A press that moves off its target before release
becomes a selection (below), so dragging across a group line never toggles
it. Targets are known by key (a group's key, a tab's session id, a
dialog's prompt id and option), never by screen row, so output streaming in
between can't move a click onto something else.

| Where | Click does | Keys today |
|---|---|---|
| A tool group's line | Opens or closes that group | Ctrl+X ↑, then Enter / ← |
| `… N more lines (ctrl+o to expand)` under a call | Opens that call's output or diff in full (up to the 400 rows an open call shows) | Ctrl+O (all at once) |
| A session link in the transcript (`@Fix the build (ses_…)`) | Opens that session in a tab | none: today the id stays in view to resume it |
| A tab in the tab strip | Switches to it | Alt+↑/↓, Ctrl+X 1…0 |
| The agent or model in the header | Opens the agent or model picker | Ctrl+X a / Ctrl+X m |
| A row in a picker, the open menu, the panel, the MCP list | Picks it, as Enter does | ↑/↓, Enter |
| Outside a picker, menu, help or panel | Closes it, as Esc does | Esc |
| A permission or question dialog's option | Answers with it, under the guard below | y / a / n, numbers, Enter |
| Outside a permission or question dialog | Nothing | |
| The prompt | Places the cursor | |
| A toast | Dismisses it | |

- Per-call output expansion is new: today only Ctrl+O expands output, for
  every call at once. A click opens one call; Ctrl+O still toggles all.
- Right-click does nothing. Middle-click: see open question 6.
- URLs and file paths aren't clickable (open question 5).

## Hover

- With hover on, the target under the pointer is tinted (the theme's
  selection background, or reverse video with `NO_COLOR`), so you can see
  what a click would do. Hover only shows; it never moves a picker's or
  the transcript cursor's selection.
- Motion arrives fast. The event loop already drains its queue before each
  frame, so many moves cost one frame, and a frame is drawn only when the
  hovered target changes.
- `tui.hover: false` (or open question 2's answer) asks for drags
  only (`?1002`), not every move.

## The wheel

- Three rows a notch, over whatever is under the pointer:
  - the transcript;
  - the prompt, when it holds more than its 8 rows (otherwise the
    transcript);
  - a dialog's scrolling text (a long permission request, the help, a
    background command's output), a picker's list, the diff viewer's
    pane.
- The wheel never answers anything, and it scrolls the transcript behind a
  permission or question dialog when the pointer is outside the dialog.
- The tab strip ignores it.

## Selecting and copying

### Selecting

| Gesture | Selects |
|---|---|
| Drag | From the press to the pointer, by character |
| Double-click | A word: a run of characters that aren't spaces or `()[]{}<>"'`,;`, so paths and URLs come whole |
| Triple-click | The whole logical line (every row a long line wrapped onto) |
| Shift-click | Extends the selection to there (where the terminal passes Shift-click on) |

- Double and triple clicks are presses on the same cell within 500 ms of
  each other.
- The selection is drawn in the theme's selection colours (reverse video
  with `NO_COLOR`), as the prompt's keyboard selection is.
- **Across scrolling:** dragging onto the transcript's top or bottom row
  scrolls one row every 50 ms while held there, and the selection follows.
  The wheel scrolls during a drag too.
- **Anchored to content, not the screen:** a selection's ends are a row
  and column within an entry's (or a group's) laid-out rows, so it stays on
  the same text while output streams in below. While a selection exists,
  the view stays on that text instead of drifting as new rows arrive.
- **Dropped** by Esc, a click elsewhere, typing in the prompt, a resize,
  or opening or closing a group above it.
- **In the prompt:** a drag selects in the prompt itself (the editor's
  existing selection), so typing replaces it, as with Shift+arrows.
- A selection stays within one area: a drag that starts in the transcript
  doesn't run into the prompt.

### What text is copied

What you see, minus the UI's own furniture:
- **Soft wraps are joined** (a wrapped line copies as one line), and the
  indent added to continuation rows is left out. Real line breaks stay.
  Trailing spaces are trimmed.
- **Left out:** the left margin and the transcript cursor's `▌`, tool
  glyphs and `✓`/`✗`, borders of the prompt and dialogs, quote bars, a
  diff's line numbers and `+`/`−` column, and `… N more lines` hint rows.
- **Code blocks aren't wrapped** (the renderer cuts them at the edge), so a
  selected code line copies whole, not just the part on screen.
- **Kept:** list bullets and numbers, and table rules (they carry the
  table's shape).
- **A collapsed group copies its summary line.** Open it first to copy its
  calls and output. (Open question 3 asks about copying the underlying
  text instead.)
- **Model text copies as rendered,** not as Markdown source.
- **Wide characters** (CJK, emoji) are selected whole: an end on a wide
  character's second column snaps to its start.
- Control characters never reach the clipboard: the text copied is the
  already-sanitised display text (`display_safe`).

This needs each laid-out row to say where it came from. `layout_tail`
returns, beside each `Line`, a small row record: its entry or group, its
row within it, whether it continues the row above (a soft wrap), which
columns are furniture, the whole text of a row cut at the edge, and its
click target if any. Line builders that
don't say otherwise get "all text, a hard break, no target", so the change
can land builder by builder. Copying a selection that's partly scrolled
out lays out only the entries between its ends.

### When it copies

- **On release,** as many terminals do: the selection is copied when the
  drag (or double or triple click) ends, with a toast: "Copied 3 lines".
- **Ctrl+C** also copies while there's a transcript selection, instead of
  what it does otherwise, as it already does for a selection in the
  prompt. Cmd+C goes to the terminal on macOS, which copies its own
  (empty) native selection, so it can't be the key.

### How it copies

| Where CodeSmith runs | How |
|---|---|
| Locally, macOS | `pbcopy`, and OSC 52 |
| Locally, Linux | `wl-copy` with `WAYLAND_DISPLAY`, else `xclip -selection clipboard` or `xsel -b` with `DISPLAY`, and OSC 52 |
| Over SSH (`SSH_CONNECTION` or `SSH_TTY` set) | OSC 52 only: a helper would copy to the remote machine's clipboard, or hang with no display |
| In tmux | `tmux load-buffer -w -`, which puts the text in tmux's buffer and sends it on to the outer terminal. Wrapping OSC 52 in tmux's passthrough (what the code does today) is dropped by tmux 3.3 and later unless `allow-passthrough` is on, and plain OSC 52 is dropped under tmux's default `set-clipboard external` |
| In GNU screen (`STY` set) | OSC 52 inside screen's DCS passthrough, in chunks under its string limit |

- Helpers run with a 2-second timeout, text on stdin, never through a
  shell.
- **Size:** at most 1 MiB of text through OSC 52 (some terminals drop
  larger ones silently). A larger selection goes through a local helper
  only; over SSH it isn't copied, and the toast says so and points to
  `/export`.
- OSC 52 has no reply, so CodeSmith can't know a terminal ignored it. Where
  it's known not to work (below) and no helper is available, the toast
  says so instead of "Copied", and names the native-selection key.
- Ctrl+C in the prompt and `session.copy.id` move to the same path.

## Prompts answered by click

The remote design's rule ([remote.md, "Prompts answered in two
places"](remote.md#prompts-answered-in-two-places), S10) covers clicks the
same way as keys. A click answers a permission or question prompt only
when:
1. the press and the release land on the same option of the same prompt
   (by its id);
2. the press came at least 300 ms after that prompt appeared, was replaced
   (a phone answered the one before, say) or moved on screen (a resize or
   relayout puts different options under the pointer);
3. that prompt is still the one on screen at the release.

Otherwise the click does nothing, not even moving the highlight. The wheel
and hover never answer. One guard (`PromptGuard`: prompt id, shown-at
time) serves keys and clicks, with a clock the tests control.

## Terminals

What's known now. Each row is checked by hand during phase 1, and this
table moves to the user docs with what was found.

| Terminal | Mouse reporting | OSC 52 copy | Native selection while captured |
|---|---|---|---|
| Terminal.app | Yes | No: local `pbcopy` only, nothing over SSH | Fn-drag; ⌘R toggles reporting (to confirm) |
| iTerm2 | Yes | Only with "Applications in terminal may access clipboard" on | Option-drag |
| kitty | Yes | Yes | Shift-drag |
| WezTerm | Yes | Yes | Shift-drag |
| Alacritty | Yes | Yes (copy only, the default) | Shift-drag |
| Ghostty | Yes | Yes | Shift-drag |
| VS Code | Yes | Depends on version and settings (to confirm) | Option-drag on macOS with `terminal.integrated.macOptionClickForcesSelection`, Shift elsewhere |
| GNOME Terminal and other VTE | Yes | No: local helper only | Shift-drag |
| Windows Terminal, over SSH | Yes | Yes | Shift-drag |
| tmux | Only with `set -g mouse on`; otherwise CodeSmith gets no mouse and behaves as today | Through `load-buffer -w` | Shift-drag reaches the outer terminal |
| GNU screen | Only with `mousetrack on` | Through passthrough, chunked | the outer terminal's key |

- A terminal that sends no mouse events leaves CodeSmith as it is today:
  nothing is mouse-only.
- `?1006` (SGR) is required; a terminal that only knows the old X10
  encoding gets no clicks past column 223. crossterm parses both.

## Accessibility

- Everything a click does has a key, and the keys don't change.
- Hover, selection and the transcript cursor don't rely on colour alone:
  `NO_COLOR` and the light themes use reverse video.
- Nothing animates for the mouse.
- `tui.mouse: false` or `/mouse` gives back the terminal's own selection,
  for anyone whose tools (a screen reader's review cursor, a magnifier's
  tracking, dictation's clicking) expect it.

## Elsewhere

- **`codesmith run`, ACP, `serve`, the remote protocol:** unchanged.
- **Slim mode** ([D23](../../DECISIONLOG.md#d23)), when it's built, follows
  the same rules.
- **Docs that change with phase 1:** `interactive-ui.md` (its "the mouse has
  no effect" paragraph and the tool groups' "no mouse" note),
  `configuration.md` (`tui.mouse`), `tool-groups.md` ("Keys (no mouse)"),
  and `troubleshooting.md` (`reset` after CodeSmith was killed with the
  mouse on).

## Tests

- **Modes:** the e2e UI test (`tests/e2e/tui.rs`, `script(1)` and a
  `vt100` screen) checks the screen's mouse mode and encoding:
  - on at start, `?1003` only with hover;
  - off with `tui.mouse: false`, after `/mouse`, while `$EDITOR` runs
    (an `EDITOR` script that waits for a file), after exit, and after a
    panic;
  - off during the pairing dialog.
- **Hit-testing** (unit, ratatui's `TestBackend`): draw a screen, then
  ask what's at each cell:
  - every target in the table, with tabs on and off, vertical tabs, the
    docked diff viewer, a dialog over the transcript, a popup;
  - a bounded property test over random layouts and sizes: every cell has
    at most one target, every target is inside the frame, coordinates
    outside the frame (huge, zero) give none and never panic.
- **Clicks:**
  - press and release on the same target acts; a release elsewhere
    doesn't; a drag from a group line selects without toggling;
  - streaming output between press and release doesn't change the target;
  - a click outside a permission dialog does nothing;
  - a paste containing mouse escape sequences is text, never a click
    (bracketed paste).
- **The prompt guard** (unit, injected clock):
  - a click 299 ms after a prompt appears is ignored, 300 ms acts;
  - a press before the prompt, released on it, is ignored;
  - the prompt replaced, or moved by a resize, between press and release:
    ignored;
  - keys and clicks share the guard;
  - a bounded stress loop of random interleavings (prompts appearing and
    being replaced, presses, releases, keys) asserting that no prompt is
    ever answered except by a press made on it at least 300 ms after it
    was shown.
- **Selection extraction** (unit, on laid-out rows):
  - soft wraps joined, hard breaks kept, continuation indents and
    trailing spaces dropped;
  - each kind of furniture left out; bullets and table rules kept;
  - a collapsed group copies its summary; an open one its calls;
  - wide characters, combining marks, tabs and right-to-left text;
  - double-click word edges, triple-click across a wrapped line;
  - ends given in either order; an empty selection copies nothing;
  - a bounded property test: selecting all of a random transcript copies
    exactly its plain text, and no copy contains a control character
    other than newline and tab.
- **Selection over time:** anchored while output streams; dropped on
  resize and on a group toggled above; autoscroll at the edges steps
  once per tick of the test clock.
- **Copying** (e2e, temp `PATH` with fake `pbcopy`, `wl-copy`, `xclip`
  and `tmux` that record their stdin and arguments):
  - local: the helper gets the text, and the OSC 52 in the raw output
    decodes to it;
  - `SSH_CONNECTION` set: no helper runs;
  - `TMUX` set: `load-buffer -w -` gets it; `STY` set: chunked
    passthrough;
  - a helper that hangs is cut off at its timeout, and the UI keeps
    drawing;
  - over the size limit: no OSC 52, the toast says why.
- **Wheel:** over the transcript, the prompt (short and long), each
  scrolling dialog and picker; never answers a dialog.
- **Render snapshots:** selection and hover in dark, light and `NO_COLOR`.

## Phases

Each is one pull request, and the UI works fully at each step.

1. **Reporting and the wheel.** `tui.mouse`, `/mouse`, `term::Modes`
   on every path and the panic hook, mouse events through the input
   thread, wheel scrolling everywhere above, and the docs. Checking the
   terminal table by hand.
2. **Clicks and hover.** The hit map recorded while drawing, every target
   in the table except dialog options, per-call output expansion, and
   hover.
3. **Selection and copy.** Row records from the layout, drag, double and
   triple click, autoscroll, the prompt's mouse selection, and the copy
   path (helpers, tmux, screen, size limit, toasts).
4. **Prompts by click.** The shared prompt guard, for keys and clicks, and
   clickable permission and question options.
5. **The diff viewer.** Clicking a file in its tree, wheel in its panes,
   selecting and copying code from it.

## Open questions

1. **Default on?** Should `tui.mouse` default to `true`? Recommended:
   **yes**, since that's what you asked for, with `/mouse` and Shift-drag as
   the ways out and a one-time toast on first start naming them.
2. **Hover by default?** It needs every pointer move reported, which some
   people notice over slow SSH links. Recommended: **on**, with
   `tui.hover: false` to turn just it off.
3. **Copy what's shown, or what's underneath?** Recommended: **what's
   shown** (a collapsed group copies its summary, model text copies as
   rendered), so the clipboard holds what you selected. A separate,
   later "copy message as Markdown" command could give the source.
4. **Copy on release, or only on a key?** Recommended: **on release**, plus
   Ctrl+C while a selection is showing. A release copy overwrites the
   clipboard, which some people dislike; `tui.copy_on_release: false` could
   offer that later if anyone asks.
5. **Clickable URLs and file paths?** Opening a link the model wrote on a
   single click is risky, and over SSH it would open on the wrong machine.
   Recommended: **not in these phases**: double-click selects a URL whole to
   copy it. Making them OSC 8 hyperlinks (which the terminal opens with
   Cmd/Ctrl+click) can be its own design.
6. **Middle-click.** With reporting on, the terminal no longer pastes
   Linux's primary selection on a middle-click (Shift+middle-click still
   does). Recommended: **middle-click pastes CodeSmith's own current
   selection into the prompt**, the way primary selection behaves, and
   does nothing when there is none.
7. **Clicking permission options.** A click is as strong as `y` or `a`.
   Recommended: **every option is clickable, "always" included**, under the
   300 ms guard, since the keys are one press too. The alternative is to
   make clicks allow only once and leave "always" to the key.
8. **The prompt guard for keys without a phone.** S10's 300 ms guard isn't
   built yet; phase 4 would build it. Recommended: **apply it always**, to
   keys and clicks, phone paired or not: a key typed for the prompt before
   should never answer a new one.
9. **A default key for `tui.mouse.toggle`?** Recommended: **none**:
   Shift-drag and `/mouse` cover it, and the leader keys are crowded.
