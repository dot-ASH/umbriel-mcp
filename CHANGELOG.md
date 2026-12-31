# Changelog

## 0.6.5 (2026-12-31)

### Changed

- `umbriel-mcp install hermes` leaves Hermes's approval dialogs on from Hermes 1.1.2, which shows
  them. Older versions still ask in the chat. Run the install again after updating Hermes.

### Fixed

- Codex could lose a screenshot chosen in its dialog. For GPT-6 models Codex runs tools from a
  script with a time limit; when the user answered after it, the model was told the script was still
  running and could stop there. Tools that ask the user now tell the model to wait for their
  result. The real fix is in Codex.

## 0.6.4 (2026-12-29)

### Added

- `umbriel-mcp install hermes` registers the server with Hermes Agent, or prints the config to
  paste when the `hermes` CLI is not installed. Hermes refuses our approval dialogs without showing
  them, so they are turned off for umbriel and the agent asks in the chat. `umbriel-mcp uninstall`
  covers Hermes too.

### Fixed

- Works in Codex without extra settings. Codex starts MCP servers without `XDG_RUNTIME_DIR`, so
  tools that need Umbriel failed. The server now uses `/run/user/<your id>` when it is missing.
- Codex gets the approval and capture dialogs. It opened a newer kind of MCP connection that has no
  place for them, so the server asked in chat instead. The server now declines that connection and
  Codex falls back to the one with dialogs.
- A description in the config dialog no longer has a line break, which Claude Code showed as a
  broken character.

## 0.6.3 (2026-12-29)

### Added

- `umbriel-mcp install codex` registers the server with Codex, or prints the config to paste when
  the `codex` CLI is not installed. `umbriel-mcp uninstall` covers Codex too.

### Changed

- Clicks, drags and scrolls pause for 50 ms after the pointer moves, and hold the button for 50 ms.
  A browser sometimes did not react to a click sent with no pause.
- Closing an approval or capture question is reported as closed without an answer. It used to be
  reported as the user refusing.

### Fixed

- Approval forms no longer carry a top-level title, which made Codex reject them without showing
  them.

## 0.6.2 (2026-12-28)

### Added

- `resize_window` takes `window_id`, and focuses that window first.

### Changed

- `toggle_fullscreen` with a `window_id` focuses that window first. It used to refuse when the
  window did not have keyboard focus.
- `click_text` clicks nothing when several places match equally well, and lists their positions.
  It used to click the first one.

### Fixed

- Labels inside thinly bordered buttons are read. OCR skipped them, so `click_text` with `Save`
  could click `Don't Save` or find nothing.

## 0.6.1 (2026-12-28)

### Added

- `launch_app` takes `url`, and opens an `http` or `https` address in the browser `command`
  names, or in your default browser when `command` is left out.
- `launch_app`, and `run_action` with `spawn`, wait up to 5 seconds for the program's window and
  report it with its id, or say that none appeared.
- `umbriel_info` reports the running umbriel-mcp version as `umbriel_mcp_version`.
- `umbriel-mcp doctor` names copies still running from before the program was last replaced, so
  you know which agents to restart. It also says when pi would ask you in the chat because its
  approval dialog is missing or outdated, or the server has another name in pi.
- `umbriel-mcp install pi --only-extension` installs or refreshes pi's approval dialog without
  touching how the server is registered.
- In pi, "what should I capture?" opens a pi dialog for screenshots and recordings, including how
  long to record.

### Changed

- Opening an installed app by name no longer asks you first, and neither does opening an `http`
  or `https` address in a browser. umbriel-mcp starts the app with the command from its own menu
  entry, not one the model wrote. Terminals, apps that run inside a terminal, launchers such as
  rofi, extra arguments, files, other kinds of address and any other command still ask.
- When several installed apps share the name, `launch_app` opens nothing and lists them.
- `close_window` that leaves the window open says the app may be asking something inside it, which
  Umbriel cannot report, and suggests a screenshot.
- `umbriel-mcp update` refreshes pi's approval dialog when it is installed, keeping an edited copy
  as a backup, and says when it is missing. This works from 0.6.1 on: after updating from 0.6.0 or
  older, run `umbriel-mcp install pi --only-extension` once. With `sudo` it only tells you how.

### Fixed

- `toggle_fullscreen` and `resize_window`, and the same actions through `run_action`, act on the
  focused window when the pointer is on another monitor. Umbriel applies them to the monitor
  under the pointer, so the pointer is moved onto the window first and the answer says so. This covers
  the other resizing actions of `run_action` too, such as `window-set-primary-extent` and
  `window-toggle-maximize`.
- `toggle_floating` without a window id acts on the focused window wherever the pointer is.
- Text with a dash in it, such as a long file name, is found when the dash sits low on the line
  or was not read.
- The `set_keybind` description no longer suggests `spawn:kitty` on every Umbriel version.

## 0.6.0 (2026-12-28)

### Added

- Calls that name the same window, by `window_id`, by a screenshot handle of it or in the text of
  `run_action`, run one at a time in the order they were sent, so typing can no longer overtake
  the click before it. Calls for different windows, or for none, still run at the same time.
  `wait_for_text` and `wait_for_change` start after earlier calls to their window but hold up
  none that follow.

### Changed

- A pointer or keyboard tool reports a bad argument (an unknown button, scroll direction or
  key, or text that cannot be typed) before it checks focus or coordinates.
- A click, scroll, drag or typing that fails partway says what had already happened, such as
  `the pointer was moved to (17, 55) and left was pressed and may still be held down`.
- `run_action` with `window-focus` or `window-focus-warp` is checked like `focus_window`: it
  returns once the window has keyboard focus, and is an error when focus does not move.

### Fixed

- `mouse_click` with an unknown button is refused before the pointer moves. Previously the
  pointer moved first.
- Another tool call can no longer move the pointer between a click's or scroll's move and its
  button press or wheel turn.
- `click_text` clicks nothing when the session locks while the screen is being read.
- `umbriel-mcp uninstall` removes pi's server entry from the folder `PI_CODING_AGENT_DIR` names,
  as well as from `~/.pi/agent`. Previously it only looked in `~/.pi/agent`, and could say
  umbriel-mcp was not registered while leaving the entry in place.
- A `PI_CODING_AGENT_DIR` starting with `~/` means the home folder, as it does in pi, so
  `umbriel-mcp install pi` puts the approval dialog where pi finds it.

## 0.5.1 (2026-12-26)

### Changed

- While the session is locked, every tool that acts or captures is refused before it runs,
  with an error naming the tool, saying the session is locked and that nothing was done. The
  read-only listings and `stop_recording` still answer while locked. Previously only
  captures, waits, input and `focus_window` were refused, and the capture, wait and input
  errors used a per-tool "nothing was …" phrase instead.
- `type_text` and `key_press` without `window_id` are refused when no window or layer surface
  holds the keyboard, instead of sending keys to nothing or to the lock screen.

## 0.5.0 (2026-12-26)

### Breaking

- Refusals, failures and "no effect" are tool results with `isError: true` and one sentence of
  text, for every tool. Only an unknown tool is still a JSON-RPC error. A user declining a
  launch, a config change or the choice of what to capture is a refusal too.
- Compositor actions check their effect in Umbriel's state before answering, instead of
  returning `ok: <action>` as soon as Umbriel accepts the request.
  - `switch_workspace`, `move_window_to_workspace`, `toggle_floating`, `toggle_fullscreen`,
    `resize_window`, `set_workspace_layout` and `toggle_overview` wait up to 1 s, and
    `close_window` and `kill_window` up to 3 s. The state is asked from Umbriel each time; the
    event stream only wakes the check early.
  - Success names what changed, such as `moved: window a (kitty, "shell") is now on DP-1:4 (id DP-1:9)`.
  - No effect is an error stating the actual state, such as
    `unchanged: window a (kitty, "shell") is still on DP-1:2 after 1 s, not on DP-1:4 (id DP-1:9)`.
  - When closing a window opens a new window from the same app, `close_window` returns
    `still open: <app> is asking "<title>" (dialog window <id>)`.
  - Asking for a state that already holds sends nothing and returns `nothing to do: …`.
  - Actions whose state Umbriel does not report return `sent <action>: its effect was not
    checked …` instead of `ok: <action>`.
  - Tools that act on the focused window are refused when no window has focus.
- `run_action` checks `workspace-switch`, `window-move-to-workspace`,
  `window-move-to-workspace-silent`, `column-move-to-workspace`, `window-toggle-floating`,
  `window-toggle-fullscreen`, the four `window-modify-*` resizes, `workspace-set-layout`,
  `overview-toggle`, `window-close` and `window-kill` like the dedicated tools, in either action
  syntax, and always sends them exactly as written. A move or resize that names another window
  with `--window` is left to the report below, because those actions act on the focused window. For the silent move, the column move and the
  resizes this replaces the earlier `sent …: windows changed` report with a checked result. Other
  actions return `sent <action>: <what> changed`, or say that nothing visible changed in windows
  (a changed title does not count), workspaces or the overview within 1 s and that it cannot
  check every action.
- A workspace is resolved before anything is sent, and the same forms work everywhere,
  `run_action` included: a position (`4`), a name, a quoted name (`"4"`), `DP-1:4` and Umbriel's
  workspace id.
  - Umbriel's workspace id is not always the position. `switch_workspace "4"` now means the fourth
    workspace, not the workspace whose id ends in 4.
  - An unknown workspace is an error listing the workspaces that exist.
  - A name on several monitors is refused with the choices unless `output` is given.
  - When `DP-1:2` is both one workspace's id and another's position, it is refused with both
    choices.
- When the session is locked, `screenshot`, `screenshot_with_ocr`, `find_text_on_screen`,
  `wait_for_text`, `wait_for_change`, `start_recording` and every input tool return an error
  naming the lock instead of a black image or input sent to the lock screen. A wait during which
  the session locks ends in the same error.
- A pointer action aimed at a window (`window_id`, a window capture's handle, or `click_text` on
  a window) is refused while the workspace overview is open, because the overview is drawn over
  every window.
- Pointer results changed wording. `mouse_move` returns `moved the pointer at screen (x, y),
  over …` instead of `pointer at x,y`. `mouse_click` and `click_text` add `, over …` after the
  screen point. `mouse_drag` names both points as `screen (x, y), over …`.
- `mouse_scroll` turns the wheel by whole notches, 15 px each, instead of sending `amount` as one
  smooth scroll of about that many pixels. `amount` must be 1 to 100 and is refused otherwise.
- A whole-screen capture's mapping now covers the monitors' logical area rather than the
  captured pixels, so on a scaled monitor its `covers` and conversion factors change.
- `find_text_on_screen`, `click_text` and `wait_for_text` return matches best first (whole
  label, then exact words, then the start of a longer word, then similar), not purely in
  reading order, and partial words inside a phrase (`ick bro`) no longer match. A miss names the
  closest texts instead of a bare "no match".
- `focus_window` refuses at once while the session is locked or a layer surface holds the
  keyboard exclusively, and says why when focus does not arrive.
- `has_keyboard_focus` in listings comes from the window Umbriel actually activates, so it is
  false everywhere while the screen is locked or a launcher holds the keyboard.

### Added

- `input_state` reports what can block input: the lock, which window, layer surface or lock
  screen holds the keyboard, exclusive layer surfaces, the overview and focus following the
  mouse, and what Umbriel does not report.
- Captures, waits and input results say what is in the way: an open overview or a layer surface
  holding the keyboard exclusively. Structured results carry it as `blocked_by`.
- A wait that times out says why nothing changed: the lock, a minimized, hidden or closed window,
  something in the way, or nothing at all. Structured results carry it as `why`.
- Screenshots, OCR captures and settled `wait_for_change` pictures return a capture handle such
  as `c7`. `mouse_click`, `mouse_move`, `mouse_drag` and `mouse_scroll` take `capture` with `x`
  and `y` in that image's pixels. The last 20 handles are kept. A handle is refused when its
  window moved, resized, closed or changed monitor, or a covered monitor's geometry or scale
  changed, and the refusal names the change.
- Captures list each monitor they cover with its logical geometry and scale, and say when a
  monitor is scaled. Every tool description says coordinates are logical pixels.
- Pointer results name the screen point and the window or layer under it, for moves, clicks,
  `click_text` and both ends of a drag. Any pointer input aimed at a window onto a point that is
  covered by another window, a layer or the overview, off its monitor, or on a window no longer
  on screen is refused, naming the cause. A point given in absolute coordinates or through a
  monitor or region handle has no target window, so it is not refused; the result names what is
  under it.
- OCR reads small and low-contrast text: captures are contrast-stretched, inverted when dark,
  and upscaled 2x up to about two 1080p monitors' worth of pixels. On a full 1906x1038 window
  this takes 1.1x (dark theme) to 1.9x (light theme) as long as before.
- Text matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses, and long
  targets (8 or more letters) match text that OCR misread slightly. Whole labels rank before the
  same word inside a longer one.
- `find_text_on_screen`, `click_text` and `wait_for_text` list up to five closest texts on a
  miss, and every match and candidate carries its screen box, similarity and confidence.
- `list_windows` gives each window a `workspace_position` such as `DP-1:4`, and
  `list_workspaces` gives each workspace a `position`.
- Listings follow Umbriel's event stream instead of asking for each call, and `doctor` checks
  that Umbriel offers it.
- `mouse_scroll` scrolls in four directions, so apps that only react to wheel notches (egui
  apps, for example) scroll too, and names the window under the pointer.

### Fixed

- The virtual pointer measures the desktop on every move instead of once at start, so absolute
  pointer positions stay right after a monitor is plugged in, removed or rescaled.
- A monitor's `enabled` flag means the same everywhere: a disabled monitor is left out of the
  pointer's reach, whole-screen captures, capture handles, the capture choices and the config
  safety check alike, and a missing flag (older Umbriel) means enabled. A capture handle whose
  monitor was disabled is refused.
- `run_action` no longer misses an effect that lands immediately: the state before the action is
  read before it is sent.

- When `WAYLAND_DISPLAY` is not set, the server finds the display from Umbriel's socket in
  `$XDG_RUNTIME_DIR`, so input, screenshot and clipboard tools work in a server started before
  the session variables existed.
- Spawn actions written in quotes or inside lists, in `run_action`, keybinds and config values,
  are recognised and refused outside the `full` profile.
- `window-move-to-workspace-silent` and `column-move-to-workspace` take `workspace:N/OUTPUT`
  like the other workspace actions on newer Umbriel.
- The pi approval dialog only takes confirmation codes from umbriel-mcp's own launch and config
  tools, ignores a result that names more than one code, and shows hidden characters and line
  breaks in what it asks about, so a crafted preview cannot disguise a program or a change.
