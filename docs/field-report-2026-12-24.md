# Umbriel MCP — field report

**Date:** 2026-12-22
**Context:** One long Pi agent session (~2 hours) driving a dual-output Wayland desktop (HDMI-A-1 + DP-1, each with numbered workspaces 1–5) almost entirely through the Umbriel MCP server (`mcp__umbriel__*` via codemode): window/workspace discovery, screenshots, focus, mouse/keyboard input, OCR text clicking, app launching, and window management. Tasks included locating a WordCraft GUI window on a hidden workspace, diagnosing a stale document buffer in it, closing it without saving through its unsaved-changes dialog, reopening a file via a system file chooser, and navigating ArtCraft Launcher settings.

## Verdict

The core compositor control — discovery, capture, focus, and input injection — is solid and production-usable. This whole session's GUI work was completed through Umbriel MCP without a crash or a silently corrupted action.

The weak spots are the convenience layer: text-based clicking, workspace addressing, scroll delivery, and one window-management call that reported success without effect. Agents can work around all of them (and did), but each workaround costs turns and introduces risk.

## Scorecard

| Capability | Result | Notes |
|---|---|---|
| `list_windows` / `list_workspaces` | ⚠️ Good data, one bug | Rich output (ids, app_id, geometry, focus). But `workspace:"4"` returned `[]` while a window sat on HDMI-A-1 workspace 4 — despite docs saying `"4"` means that workspace on every monitor. Had to list all windows and filter client-side by global id (`ws-4`). Workspace names duplicate across outputs (each monitor has 1–5), making name-based addressing ambiguous. |
| `screenshot` (window / region) | ✅ Excellent | Capturing hidden-workspace windows without switching (`window_id`) worked every time. Region crops at 1:1 were precise enough to click a dialog button from a crop. Saving to file and reading it back was the main verification loop. |
| `focus_window` | ✅ Excellent | Verifies keyboard focus before returning; refuses honestly when focus has moved (e.g. user in Discord) instead of misfiring. Best safety behaviour in the set. |
| Mouse move / click | ✅ After learning coordinates | Accurate once positions were crop-verified. Initial misses came from coordinate-space confusion (below). |
| `key_press` / `type_text` | ✅ Reliable | Focus-gated typing into a file chooser's name field worked first try (71 chars). Chords (Ctrl+Z, Tab, Space, Escape, Page_Down) behaved as expected. |
| `click_text` (OCR click) | ⚠️ Hit-or-miss | Short single-word targets worked: File, Close, Advanced, General, Apps. Failures: long names (`Nafees Ashker Sakir - Software Engineer CV.docx` → no match), punctuation (`Don't Save`, `Launch options...` → no match). Small text is missed entirely. |
| `screenshot_with_ocr` | ❌ Weak | Garbled output ("Natees Asher Sakir", "Marketing-briet"); dialog buttons not read at all. Least useful tool tried. |
| `launch_app` + `confirm_launch` | ✅ Works as designed | Consent-code flow worked; the friction is intentional. One-time code with 10-minute expiry is reasonable for Wayland control. |
| `close_window` | ✅ Reliable | Closed multiple WordCraft windows cleanly. |
| `move_window_to_workspace` | ❌ False success | Returned `ok` but the window stayed on its original workspace. Silent no-ops are the worst failure mode for automation — the agent believes state it is not in. |
| `mouse_scroll` | ⚠️ Unreliable | Repeatedly did nothing visible on egui scroll panes (Launcher settings, WordCraft backstage) even with the pointer over the pane. Hard to distinguish egui behaviour from event delivery, but as an agent it could not be relied on. |
| Clipboard, recording, rules/config tools | — Untested | Not needed in this session. |

## What met expectations

- **Hidden-workspace capture** — `window_id` screenshots diagnosed a stale WordCraft document (old 778-word buffer vs. 788-word file on disk) on workspace 4 without switching the user away from their active workspace.
- **Focus safety gates** — `key_press` / `type_text` refused to fire when another window (Discord) held focus, with a message explaining why and suggesting asking the user. Correct failure mode; prevented mis-typed input.
- **Screenshot coordinate metadata** — the "screen_x = image_x × scale + offset" line in every capture enabled precise crop-based clicking once used.
- **Consent-gated app launch** — worked exactly as a safety-conscious design should.
- **Window identity stability** — ids persisted across resizes/tiling changes within a session; re-acquiring geometry was sufficient after layout changes.

## What didn't

### 1. Workspace filter returns empty for a valid workspace

`list_windows({workspace: "4"})` returned `[]` while a WordCraft window was open on HDMI-A-1 workspace 4 (global id `ws-4`). The tool description says `"4"` should mean that workspace on every monitor. Either the filter semantics or the documentation is wrong. Workaround used: list all windows and filter by global workspace id client-side — expensive and unintuitive.

Related: `list_workspaces` returns two monitors' workspaces both named `1`–`5`. Names alone are ambiguous across outputs; only global ids (`ws-4`, `ws-16`, …) are unambiguous, and those are not guessable from the display name.

### 2. `move_window_to_workspace` reports success without moving

Called on the focused WordCraft window with `{workspace: "4", output: "HDMI-A-1"}`; returned `ok`, but subsequent `list_windows` still showed the window on its original workspace. No error, no partial-state report — the agent proceeded believing the window had moved.

### 3. Coordinate spaces are ambiguous on scaled outputs

A 950×1038 window reported in screenshot metadata as covering a 1906×1038 screen area. Window-relative mouse coordinates were rejected as "outside window, which is 950×1038" for values that are in-bounds in absolute screen space. Early clicks (menu bar, settings gear, dialog button) missed by tens of pixels until positions were verified against 1:1 region crops. Tool results do echo the resolved absolute point ("clicked left at screen (x, y)"), which helped — but the initial space mismatch cost several turns.

### 4. `click_text` matching is brittle

- Long targets fail: full filenames with spaces/dots returned "no match" even though the text was plainly on screen.
- Punctuation breaks matching: `Don't Save` and `Launch options...` not found.
- Small UI text is missed entirely (same ceiling as `screenshot_with_ocr`).
- Failures return no candidates or bounding boxes, so the agent cannot fall back gracefully within the tool.

### 5. Scroll events do not reliably reach scroll areas

Wheel events over egui scroll panes (Launcher settings pages, WordCraft backstage) repeatedly produced no visible scroll. It is unclear from the agent side whether this is event delivery (focus/hover) or app-side handling; either way, agents cannot depend on `mouse_scroll` for navigation and fall back to clicking/keyboard paging.

### 6. OCR quality floor

`screenshot_with_ocr` garbles small text and misses button labels. `click_text` inherits this ceiling. Coordinate-based clicking with crop verification was consistently more reliable than text-based clicking in dense UI.

## Confounders (not Umbriel bugs)

- **Egui repaint lag:** ArtCraft Launcher sets `repaint_on_widget_change: false`, so screenshots sometimes showed the previous frame after an action. Umbriel's captures were faithful; the app simply hadn't repainted. A follow-up capture after a pointer move resolved apparent "stale screenshot" confusion. Worth documenting for agents debugging egui targets.
- **Concurrent user interaction:** the user was also moving/resizing windows and switching focus (e.g. into Discord) during the session. Focus-gated tools correctly refused to fire during those windows; geometry caches invalidated whenever tiling changed. Re-listing and re-screenshotting before acting handled it.
- **Multi-instance windows:** WordCraft opens one window per document; window titles alone don't identify the session a tool call will land in. Pid + window id from `detail: true` listing was needed to disambiguate.

## Recommendations (prioritised)

1. **Fix workspace addressing.** Make `workspace: "4"` behave as documented (position on every monitor) or reject bare positions with an error naming the required full-id form (`HDMI-A-1:4`). Surface output alongside workspace name everywhere (`list_workspaces` already has it — echo it in `list_windows` results and error messages).
2. **Verify moves.** After `move_window_to_workspace`, re-read the window and report actual vs. requested workspace. Never return bare `ok` on a no-op.
3. **Unify coordinate reporting.** State logical and absolute geometry consistently in list/screenshot output (or pick one space and say so in every tool description). Echo resolved absolute points in move/scroll results too, not just clicks.
4. **Harden `click_text`.** Normalize matching (casefold, strip punctuation, token/fuzzy match for long strings), and on failure return the best near-miss candidates with bounding boxes instead of a bare "no match".
5. **Scroll delivery.** Confirm wheel events reach egui scroll areas on unfocused windows; if the compositor requires focus/hover, have the tool focus first or return a hint when the target window lacks focus.
6. **OCR floor.** Small-text OCR needs improvement before `screenshot_with_ocr` is trustworthy in agent loops; until then, document crop+coordinate clicking as the reliable path.

## Bottom line

The bones are right: discovery, capture, focus, and input are trustworthy, and the safety gates (focus checks, launch consent) behaved exemplarily — refusing to fire is exactly what a desktop-control agent should do. Fix the workspace filter, the false-success move, and `click_text` matching, and Umbriel MCP goes from "usable with workarounds" to "the agent never needs workarounds."
