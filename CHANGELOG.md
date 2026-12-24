# Changelog

## Unreleased (0.5.0)

### Breaking

- `find_text_on_screen`, `click_text` and `wait_for_text` return matches best first (whole
  label, then exact words, then inside a longer word, then similar), not purely in reading
  order, and partial words inside a phrase (`ick bro`) no longer match. A miss names the closest
  texts instead of a bare "no match".

- Pointer results changed wording. `mouse_move` returns `moved the pointer at screen (x, y),
  over …` instead of `pointer at x,y`. `mouse_click` adds `, over …` after the screen point.
  `mouse_drag` names both points as `screen (x, y), over …`.
- A whole-screen capture's mapping now covers the monitors' logical area rather than the
  captured pixels, so on a scaled monitor its `covers` and conversion factors change.

- Compositor actions check their effect in Umbriel's live state before answering, instead of
  returning `ok: <action>` as soon as Umbriel accepts the request.
  - `switch_workspace`, `move_window_to_workspace`, `toggle_floating`, `toggle_fullscreen`,
    `resize_window`, `set_workspace_layout` and `toggle_overview` wait up to 1 s, and
    `close_window` and `kill_window` up to 3 s.
  - When closing a window opens a new window from the same app, `close_window` returns
    `still open: <app> is asking "<title>" (dialog window <id>)`.
  - Actions whose state Umbriel does not report return `sent <action>: its effect was not
    checked …` instead of `ok: <action>`.
  - Success names what changed, such as `moved: window a (kitty, "shell") is now on DP-1:4 (id DP-1:9)`.
  - No effect is an MCP error (`isError`) stating the actual state, such as
    `unchanged: window a (kitty, "shell") is still on DP-1:2 after 1 s, not on DP-1:4 (id DP-1:9)`.
  - Asking for a state that already holds sends nothing and returns `nothing to do: …`.
  - Tools that act on the focused window are refused when no window has focus.
- Refusals, failures and "no effect" are tool results with `isError: true` and one sentence of
  text, for every tool. Only an unknown tool is still a JSON-RPC error.
- `run_action` checks `workspace-switch`, `window-move-to-workspace`, `window-toggle-floating`,
  `window-toggle-fullscreen`, `workspace-set-layout`, `overview-toggle`, `window-close` and
  `window-kill` like the dedicated tools, in either action syntax, and always sends them. Other
  actions return `sent <action>: <what> changed`, or say that nothing visible changed in windows,
  workspaces or the overview within 1 s and that it cannot check every action.
- A workspace is resolved before anything is sent, and the same forms work everywhere: a
  position (`4`), a name, `DP-1:4` and Umbriel's workspace id.
  - Umbriel's workspace id is not always the position. `switch_workspace "4"` now means the fourth
    workspace, not the workspace whose id ends in 4.
  - When `DP-1:2` is both one workspace's id and another's position, it is refused with both
    choices.
  - An unknown workspace is an error listing the workspaces that exist.
  - A name on several monitors is refused with the choices unless `output` is given.
- When the session is locked, `screenshot`, `screenshot_with_ocr`, `find_text_on_screen`,
  `wait_for_text`, `wait_for_change` and every input tool return an error naming the lock instead
  of a black image or input sent to the lock screen.

### Added

- OCR reads small and low-contrast text: captures are contrast-stretched, inverted when dark,
  and upscaled 2x up to about two 1080p monitors' worth of pixels. On a full 1906x1038 window
  this takes 1.1x (dark theme) to 1.9x (light theme) as long as before.
- Text matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses, and long
  targets (8 or more letters) match text that OCR misread slightly. Whole labels rank before the
  same word inside a longer one.
- `find_text_on_screen`, `click_text` and `wait_for_text` list up to five closest texts on a
  miss, and every match and candidate carries its screen box, similarity and confidence.

- Screenshots, OCR captures and settled `wait_for_change` pictures return a capture handle such
  as `c7`. `mouse_click`, `mouse_move`, `mouse_drag` and `mouse_scroll` take `capture` with `x`
  and `y` in that image's pixels. The last 20 handles are kept. A handle is refused when its
  window moved, resized, closed or changed monitor, or a covered monitor's geometry or scale
  changed, and the refusal names the change.
- Captures list each monitor they cover with its logical geometry and scale, and say when a
  monitor is scaled. Every tool description says coordinates are logical pixels.
- Pointer results name the screen point and the window or layer under it, for moves, clicks and
  both ends of a drag, as scrolling already did. Any pointer input through a window capture's
  handle onto a point that is now covered by another window or a layer, off its monitor, or on
  a window no longer on screen is refused, naming the cause. A point given in absolute
  coordinates or through a monitor or region handle has no target window, so it is not refused;
  the result names what is under it.

- `list_windows` gives each window a `workspace_position` such as `DP-1:4`, and
  `list_workspaces` gives each workspace a `position`.
- Captures, waits and input results say what is in the way: an open overview or a layer surface
  holding the keyboard exclusively. Structured results carry it as `blocked_by`.
- A wait that times out says why nothing changed: the lock, a minimized, hidden or closed window,
  something in the way, or nothing at all. Structured results carry it as `why`.
- Listings follow Umbriel's event stream, and `doctor` checks it.
- `mouse_scroll` turns the wheel by whole notches in four directions and names the window under
  the pointer.
