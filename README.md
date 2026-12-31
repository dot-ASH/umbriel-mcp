<div align="center">

<img src="assets/icon.svg" width="88" alt="umbriel-mcp icon">

# umbriel-mcp

**Give your agent hands on [Umbriel](https://docs.noctalia.dev/umbriel/).**<br>
An MCP server that lets coding agents see, drive and configure the Umbriel Wayland compositor,
and checks every action against what Umbriel reports.

[![crates.io](https://img.shields.io/crates/v/umbriel-mcp?style=flat-square&color=C8FF3D&labelColor=0B0C0E)](https://crates.io/crates/umbriel-mcp)
[![CI](https://img.shields.io/github/actions/workflow/status/dot-ASH/umbriel-mcp/ci.yml?branch=main&style=flat-square&label=CI&labelColor=0B0C0E)](https://github.com/dot-ASH/umbriel-mcp/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/dot-ASH/umbriel-mcp?style=flat-square&labelColor=0B0C0E)](https://github.com/dot-ASH/umbriel-mcp/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-F2F3EE?style=flat-square&labelColor=0B0C0E)](LICENSE)

[Website](https://umbriel-mcp.sakirashker.com) ·
[Install](#install) ·
[Tools](#tools) ·
[Profiles](#profiles) ·
[Changelog](CHANGELOG.md)

</div>

---

| See | Control | Drive | Configure |
|---|---|---|---|
| Capture windows, even on hidden workspaces, read text with OCR, wait for pixels to settle | Focus, move, resize and switch workspaces, each checked in Umbriel's state | Move, click, scroll, drag and type Unicode, only into the window you aimed at | Change settings, keybinds and rules against Umbriel's own schema, with your approval |

State and actions go straight to Umbriel's IPC socket, with no shelling out to the CLI. Pointer,
keyboard and clipboard use Wayland protocols directly; only screen capture and OCR call external
programs.

> [!WARNING]
> **Full access means full control of your desktop.** In the default `full` profile an agent can
> open your installed apps, run any command you approve, type and click anywhere, read and
> overwrite your clipboard, and see your screen. Use the [profiles](#profiles) to grant less.

> [!NOTE]
> A best-effort personal project tracking an actively evolving compositor. Expect 0.x behavior
> changes and breakage when Umbriel changes. No support promise beyond spare time.

## Quick start

```sh
curl -fsSL https://raw.githubusercontent.com/dot-ASH/umbriel-mcp/main/install.sh | sh
umbriel-mcp doctor               # check socket, input protocols and screen helpers
umbriel-mcp install claude-code  # or: pi, codex, hermes, vscode, opencode, cursor, zed
```

Restart your harness, then ask it *"What's on workspace 4?"*

## Compatibility

A static binary for **x86_64** and **aarch64** Linux with no runtime libraries. If Umbriel runs on
your system, this server should.

| Distribution | Umbriel | umbriel-mcp |
|---|---|---|
| Arch Linux | AUR `umbriel-git` | `makepkg` from this repo (AUR package planned) |
| Ubuntu 26.04+ | Noctalia APT repository (`umbriel`) | release binary |
| Debian Trixie / Sid | Noctalia APT repository (`umbriel`) | release binary |
| Fedora | Terra (`umbriel-nightly`) | release binary |
| anything else | [Umbriel's installation page](https://docs.noctalia.dev/umbriel/installation/) | release binary or `cargo install` |

> [!IMPORTANT]
> On Arch, the AUR package named `umbriel` is a placeholder, not the compositor. Install
> `umbriel-git`.

<details>
<summary>Older Ubuntu, and Umbriel's action syntax change</summary>

Older Ubuntu releases are not supported because Umbriel is not packaged for them.

Umbriel builds from late October 2026 on changed how actions are sent: they take separate
words (`workspace-switch 2 --output DP-1`) instead of `name:argument`
(`workspace-switch:2/DP-1`). umbriel-mcp 0.4.2 and newer detect which form the running Umbriel
uses and work with both, including when Umbriel is upgraded while a session runs; older
umbriel-mcp versions fail on newer Umbriel with `unknown command: msg`. `umbriel-mcp doctor`
shows which form your Umbriel uses.

</details>

## Install

Each path installs Umbriel, the screen helpers and `umbriel-mcp`, then checks the result. Skip
the Umbriel step if you already run it. The Umbriel commands come from
[its installation page](https://docs.noctalia.dev/umbriel/installation/); check there if they
have changed.

<details>
<summary><b>Arch Linux</b></summary>

```sh
yay -S umbriel-git                                             # the compositor, if needed
sudo pacman -S grim tesseract tesseract-data-eng wf-recorder   # screenshots, OCR, recording
```

Then install the server as a pacman package built from this repository's recipe. It downloads
the prebuilt release binary and checks its checksum, so nothing is compiled:

```sh
git clone https://github.com/dot-ASH/umbriel-mcp
cd umbriel-mcp/packaging/aur-bin
makepkg -si
umbriel-mcp doctor
```

Remove it later with `sudo pacman -R umbriel-mcp-bin`. An AUR package of the same name is
planned; this section will switch to `yay -S umbriel-mcp-bin` once it is published.

</details>

<details>
<summary><b>Ubuntu 26.04 and newer</b></summary>

1. Install Umbriel from the Noctalia APT repository (amd64 and arm64 only), if needed:

   ```sh
   wget https://pkg.noctalia.dev/deb/nickh-archive-keyring.deb
   sudo dpkg -i nickh-archive-keyring.deb
   sudo wget -O /etc/apt/sources.list.d/noctalia-resolute.sources \
     https://pkg.noctalia.dev/deb/noctalia-resolute.sources
   sudo apt update
   sudo apt install umbriel
   ```

2. Install the screen helpers:

   ```sh
   sudo apt install grim tesseract-ocr tesseract-ocr-eng wf-recorder
   ```

3. Install the server:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/dot-ASH/umbriel-mcp/main/install.sh | sh
   ```

   This downloads the latest release for your architecture, checks it against the release's
   `SHA256SUMS`, installs it to `~/.local/bin/umbriel-mcp` (no `sudo`), and runs
   `umbriel-mcp doctor`. Ubuntu adds `~/.local/bin` to `PATH` at login once the folder exists,
   so log out and back in if `umbriel-mcp` is not found afterwards. If you installed an older
   version into `/usr/local/bin`, the script tells you to remove it.

4. Check the setup from a terminal inside the Umbriel session:

   ```sh
   umbriel-mcp doctor
   ```

</details>

<details>
<summary><b>Debian Trixie and Sid</b></summary>

Same as Ubuntu, with the Debian repository source and, on Trixie, the backports suite:

```sh
wget https://pkg.noctalia.dev/deb/nickh-archive-keyring.deb
sudo dpkg -i nickh-archive-keyring.deb
sudo wget -O /etc/apt/sources.list.d/noctalia-trixie.sources \
  https://pkg.noctalia.dev/deb/noctalia-trixie.sources        # Sid: noctalia-unstable.sources
sudo apt update
sudo apt install -t trixie-backports umbriel                  # Sid: sudo apt install umbriel
sudo apt install grim tesseract-ocr tesseract-ocr-eng wf-recorder
```

Then install the server, which also runs `umbriel-mcp doctor`:

```sh
curl -fsSL https://raw.githubusercontent.com/dot-ASH/umbriel-mcp/main/install.sh | sh
```

</details>

<details>
<summary><b>Fedora</b></summary>

```sh
sudo dnf install umbriel-nightly                              # from the Terra repository
sudo dnf install grim tesseract tesseract-langpack-eng wf-recorder
```

Then install the server, which also runs `umbriel-mcp doctor`:

```sh
curl -fsSL https://raw.githubusercontent.com/dot-ASH/umbriel-mcp/main/install.sh | sh
```

</details>

<details>
<summary><b>Other distributions, and Cargo</b></summary>

Install Umbriel following [its installation page](https://docs.noctalia.dev/umbriel/installation/),
then `grim`, `tesseract`, and Tesseract's English data (`eng.traineddata`) from your package
manager. Install the server with the script above, or build it with Cargo (needs Rust 1.89 or
newer, for example from [rustup](https://rustup.rs)):

```sh
cargo install umbriel-mcp --locked
```

`umbriel-mcp doctor` names the exact packages to install on Arch, Debian/Ubuntu, and Fedora,
and gives generic guidance elsewhere.

</details>

<details>
<summary><b>Manual install without the script</b></summary>

```sh
arch=$(uname -m)   # x86_64 or aarch64
tag=v0.6.5
base="https://github.com/dot-ASH/umbriel-mcp/releases/download/$tag"
curl -LO "$base/umbriel-mcp-$tag-$arch-linux.tar.gz"
curl -LO "$base/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf "umbriel-mcp-$tag-$arch-linux.tar.gz"
install -Dm755 "umbriel-mcp-$tag-$arch-linux/umbriel-mcp" ~/.local/bin/umbriel-mcp
```

</details>

### Requirements

Pointer, keyboard and clipboard need nothing beyond a running Umbriel session. These programs
are needed only for the screen tools:

| Program | Used for | Arch | Debian/Ubuntu | Fedora |
|---|---|---|---|---|
| `grim` | screenshots of the screen, a monitor or a region, and OCR on them (windows are captured without it) | `grim` | `grim` | `grim` |
| `tesseract` | `screenshot_with_ocr`, `find_text_on_screen`, `click_text` | `tesseract` | `tesseract-ocr` | `tesseract` |
| English OCR data | same | `tesseract-data-eng` | `tesseract-ocr-eng` | `tesseract-langpack-eng` |
| `wf-recorder` | `start_recording`, `stop_recording` | `wf-recorder` | `wf-recorder` | `wf-recorder` |

The tools are always listed; a call that needs a missing program fails with an error naming
the package to install.

<details>
<summary>How the socket and display are found</summary>

The socket is found through `UMBRIEL_SOCKET`, falling back to
`$XDG_RUNTIME_DIR/umbriel-$WAYLAND_DISPLAY.sock`.

When `WAYLAND_DISPLAY` is not set, the server reads the display name from the
`umbriel-<display>.sock` file in `$XDG_RUNTIME_DIR` (and uses `wayland-0` if there is none),
so keyboard, pointer, screenshot and clipboard tools work in a server started before the
session variables existed. When `XDG_RUNTIME_DIR` is not set either, the server uses
`/run/user/<your user id>` if that folder exists and is yours.

</details>

### Checking your setup

`umbriel-mcp doctor` verifies that the Umbriel socket is reachable, that the compositor offers
the virtual-pointer and virtual-keyboard protocols, and that `grim`, `tesseract`, Tesseract's
English data and `wf-recorder` are installed. Each problem is listed with the command to fix it
on Arch, Debian/Ubuntu and Fedora, or generic advice elsewhere. It exits with status 0 only when
everything is ready.

## Register with your harness

```sh
umbriel-mcp install pi            # also: claude-code, codex, hermes, vscode, opencode, cursor
umbriel-mcp install zed           # prints config to paste
umbriel-mcp install claude-code --profile no-exec
```

umbriel-mcp registers itself through each harness's own CLI and never edits their config files
itself:

| Harness | Runs |
|---|---|
| pi | `pi mcp add` with direct exposure and a description |
| Claude Code | `claude mcp add --scope user` |
| Codex | `codex mcp add` |
| Hermes | `hermes mcp add`, then turns its approval dialog on or off for umbriel, by Hermes version |
| VS Code | `code --add-mcp` |
| opencode | `opencode mcp add` |
| Cursor | `cursor-agent mcp add`, if your `cursor-agent` has it |
| Zed | nothing: Zed has no CLI for this, so the config to paste is printed |

Any other MCP client can use the plain stdio form:

```json
{
  "mcpServers": {
    "umbriel": { "command": "umbriel-mcp", "args": [] }
  }
}
```

<details>
<summary>Details</summary>

If Codex's, Hermes's, opencode's or Cursor's CLI is not installed, or Cursor's has no `mcp add`, the config to
paste is printed instead. A profile is added to the registration only if you pass
`--profile`, so the default stays `full`.

Installing for Codex or Hermes again replaces its whole `umbriel` entry, including options you added
to it.

Codex passes only a few environment variables to MCP servers. umbriel-mcp finds Umbriel without
them, but if you moved your config with `XDG_CONFIG_HOME`, add this line to the `umbriel` entry in
`~/.codex/config.toml`:

```toml
env_vars = ["XDG_CONFIG_HOME"]
```

Hermes connects to umbriel-mcp first and asks which tools to enable, so run the install in a
terminal. From Hermes 1.1.2 on, the install leaves Hermes's approval dialog on for umbriel. Older
versions refuse it without showing it (seen in 0.18.2), so there it is turned off for umbriel only,
and the agent asks you in the chat instead. Run the install again after updating Hermes. Hermes's
chat gateways, such as Telegram, may also send back empty answers, which count as no. If approvals
are refused there without asking you, turn the dialog off:

```sh
hermes config set mcp_servers.umbriel.elicitation.enabled false
```

The pi registration uses direct exposure, so the model sees the tools in its tool list and
answers "what's on workspace 4?" with one `list_windows` call instead of searching for tools or
trying `hyprctl`. If you registered pi by hand earlier, run `umbriel-mcp install pi` again to
switch to direct exposure. The Zed snippet keeps `"args": []` because Zed rejects its whole
settings file if it is missing.

</details>

## Profiles

`--profile` limits what the server will do. Every tool stays visible in every profile; a call
the profile does not allow returns an error that names the profile.

| Profile | Allows |
|---|---|
| `full` (default) | everything, including `launch_app` and spawn actions; anything but opening an installed app or a web page asks you first |
| `no-exec` | everything except starting programs: `launch_app` and any `run_action` that spawns are refused |
| `read-only` | queries, screenshots, OCR, and reading the clipboard |

> [!CAUTION]
> `no-exec` stops the server from starting programs; it is not a sandbox. An agent that can type
> into a focused terminal can still run commands through the input tools.

<details>
<summary>What opens without asking in <code>full</code></summary>

`launch_app` and `run_action` with `spawn` open these without asking you:

- an app from your app menu, given by name alone. It is started with the command from its own
  menu entry, never one the model wrote.
- an `http` or `https` address in a browser, or in your default browser when none is named.

Terminals, apps that run inside one, launchers that can run commands (such as rofi), extra
arguments, files, other kinds of address and every other command still ask. Two limits to know
about: a code editor opens without asking even if it has a terminal built in (as does a terminal
whose menu entry never says it is one), and a misled agent could put private text into a web
address it opens. Use `no-exec` to block all of it.

When a program does need your approval, umbriel-mcp shows the exact command, the same way config
changes do: a dialog where the client supports one, otherwise a one-time code the model passes to
`confirm_launch` after you agree. The question offers to stop asking about programs for the rest
of the session; that permission is separate from the one for config changes, and a new session
asks again.

</details>

## Tools

47 tools, grouped by what they do. While the session is locked, only the 11 marked 🔓 still
answer; everything else is refused before it runs.

| Group | Tools |
|---|---|
| **Inspect** | `list_windows` 🔓 · `list_workspaces` 🔓 · `list_outputs` 🔓 · `list_layers` 🔓 · `get_active_window` 🔓 · `input_state` 🔓 |
| **About Umbriel** | `umbriel_info` 🔓 · `list_actions` 🔓 · `config_options` 🔓 · `read_config` 🔓 |
| **Windows & workspaces** | `switch_workspace` · `focus_window` · `close_window` · `kill_window` · `move_window_to_workspace` · `toggle_fullscreen` · `toggle_floating` · `resize_window` · `set_workspace_layout` · `toggle_overview` · `run_action` |
| **Programs** | `launch_app` · `confirm_launch` |
| **Input** | `mouse_move` · `mouse_click` · `mouse_scroll` · `mouse_drag` · `type_text` · `key_press` |
| **Screen** | `screenshot` · `screenshot_with_ocr` · `find_text_on_screen` · `click_text` · `wait_for_text` · `wait_for_change` |
| **Clipboard** | `clipboard_read` · `clipboard_write` |
| **Recording** | `start_recording` · `stop_recording` 🔓 |
| **Settings** | `set_option` · `reset_option` · `set_keybind` · `remove_keybind` · `add_rule` · `replace_rule` · `remove_rule` · `apply_config_change` |

Every refusal, failure or "no effect" comes back as a tool result marked `isError`, with one
sentence saying what is true and what to do next, including when you decline a launch or a
change. Only an unknown tool name is a protocol error.

<details>
<summary><b>Inspection</b>: brief listings, <code>detail</code>, and <code>input_state</code></summary>

Window and monitor listings are brief by default: id, app, title, place, size, workspace and
`has_keyboard_focus` for windows; name, position, size, current mode, scale and workspace for
monitors. Pass `detail: true` for every field Umbriel reports, including every display mode.
`has_keyboard_focus` comes from the window Umbriel actually activates, so it is false everywhere
while the screen is locked or a launcher holds the keyboard.

`input_state` tells "blocked" apart from "nothing happened": whether the session is locked
(from logind), which window, layer surface or lock screen holds the keyboard, layer surfaces
that take the keyboard exclusively, whether the overview is open and whether focus follows the
mouse. Umbriel does not report pointer grabs, pointer constraints, shortcut inhibitors, input
capture sessions or the surface under the pointer, and the tool says so.

Windows, workspaces, outputs and layers are followed through Umbriel's event stream while the
server runs, so `list_workspaces`, `list_outputs`, `list_layers` and the window list itself come
from the stream. `list_windows` and `get_active_window` still ask Umbriel who holds the keyboard
when the stream does not say. An Umbriel without the event stream, or a stream that keeps
dropping, is asked directly on every call instead. `umbriel-mcp doctor` checks whether Umbriel
offers the stream; it cannot see what an already-running server is using. Checking an action's
effect always asks Umbriel directly.

</details>

<details>
<summary><b>Checked actions</b>: every window and workspace action verifies its effect</summary>

Each action checks its effect in Umbriel's state before answering: up to 1 second, or 3 for
`close_window` and `kill_window`. The result says what changed, such as `moved: window a
(kitty, "shell") is now on DP-1:4 (id DP-1:9)`. An action that had no effect is an error stating
the actual state, such as `unchanged: window a (kitty, "shell") is still on DP-1:2 after 1 s`.
Starting a program waits up to 5 seconds and names the window that opened, or says none did.
A close that makes the app ask something returns `still open: <app> is asking "<title>"` with
the dialog's window id. A question drawn inside the app's own window is invisible to Umbriel, so
the result then only says the app may be asking something. Asking for a state that already holds
sends nothing.

Umbriel applies fullscreen and resizing to the monitor under the pointer. When that is not the
focused window's monitor, the pointer is moved onto the window first, and the result says so.
`toggle_fullscreen` and `resize_window` take a `window_id`: that window is focused first, which
also shows its workspace, and nothing is done if it cannot be. Pass it when the pointer may be on
another monitor, because Umbriel takes focus away when the pointer moves to an empty workspace.

`run_action` accepts any action `list_actions` shows, written either way
(`workspace-switch 2 --output DP-1` or `workspace-switch:2/DP-1`), so the compositor's full verb
set stays reachable even where there is no dedicated tool. Actions with a dedicated tool are
checked the same way, as are silent and column moves, and a workspace that does not exist is
refused before anything is sent. The text is sent to Umbriel exactly as written. Any other action
reports whether windows, workspaces or the overview changed within a second.

Workspaces in Umbriel belong to an output rather than to a global pool. Every tool that takes a
workspace accepts a position (`4`), a name, a quoted name (`"4"`), a monitor and position
(`DP-1:4`) or Umbriel's workspace id, with an optional `output` to pick a monitor. Umbriel's
workspace id is not always the position, so listings give both: `workspace` and
`workspace_position` for windows, `id` and `position` for workspaces. An unknown workspace is
refused with the ones that exist, and a name found on several monitors is refused with the
choices.

</details>

<details>
<summary><b>Input</b>: keeping clicks and keys where they were meant to go</summary>

These drive your real mouse and keyboard, so they collide with you if you use the desktop at the
same time; the server tells agents to ask before taking over.

- `type_text` and `key_press` take a `window_id`: if that window does not have keyboard focus,
  nothing is done and the error names what has it, including the lock screen. Without
  `window_id`, they are refused when no window or layer surface holds the keyboard.
- `focus_window` refuses at once while the session is locked or a layer surface holds the
  keyboard exclusively. When focus does not arrive, it says why; with focus following the
  mouse, the window under the pointer can take focus straight back, and `warp_cursor: true`
  avoids that.
- `mouse_click`, `mouse_move`, `mouse_scroll` and `mouse_drag` take a `window_id` with `x` and
  `y` counted from that window's top-left corner. A window that is not on screen, a point
  outside it, a point scrolled out of view or past the monitor's edge, or a point covered by a
  menu, overlay, floating window or an overlapping tile is refused, so the pointer never lands
  on something else. Umbriel reports a window's own size, which can be larger than its tile;
  the part outside the tile cannot receive the pointer.
- They also take a `capture`, the handle a screenshot returned (such as `c7`), with `x` and `y`
  in that image's own pixels, so no coordinate conversion is needed. The last 20 handles are
  kept. A window capture's handle is refused once the window has moved, resized, closed or
  changed monitor, or its monitor's scale changed; a monitor or region capture's handle once its
  monitor's geometry or scale changed. The refusal says what changed: take a new screenshot.
- Every coordinate is in logical pixels, the space Umbriel lays windows out in. Only a capture
  handle's `x` and `y` are image pixels.
- Pointer results name the screen point and the window or layer under it. After typing,
  pressing, clicking or dragging, the result also says which window has keyboard focus.
- `mouse_scroll` turns the wheel by whole notches (1 to 100, default 3) up, down, left or
  right, as a real mouse wheel does, so apps that only react to wheel notches (egui apps, for
  example) scroll too.

`key_press` takes chords such as `ctrl+shift+Tab`, `super+q`, `F5` or `alt+Left`; an uppercase
letter (`ctrl+A`) implies Shift. `type_text` accepts any Unicode text, with `\n` typed as Return
and `\t` as Tab.

</details>

<details>
<summary><b>Screen and clipboard</b>: captures, OCR, text matching and waits</summary>

- With a `window_id`, captures and text search cover only that window, taken straight from
  Umbriel: even on a hidden workspace, scrolled out of view or under another window, without
  switching to it, and without `grim`. This leaves your other windows out of the picture. If
  Umbriel cannot provide it, `grim` 1.5 or newer is used instead; an older `grim` can only
  capture the screen area of a window that is fully in view and uncovered, and says so.
- With a `region` (`x`, `y`, `width`, `height` in screen coordinates), they cover only that
  rectangle, at full resolution, to zoom in on a detail.
- Every capture says when it was taken, and notes when a window's title changed since its last
  capture, which usually means it shows a different page or someone else is using it.
- Besides the image and its description, captures, text searches and waits return the same
  facts as structured data: the area, the screen rectangle covered, the pixels captured, the
  conversion from image to screen coordinates, the time, how it was captured, and any text
  matches with their screen coordinates.
- `save_to` also saves the full-resolution capture as a PNG at an absolute path (or `~/...`).
  It must end in `.png`, and an existing file is replaced only if it is already a PNG.
- On a scaled monitor, image coordinates are converted to the screen's logical coordinates,
  which is what clicks use. Captures list each monitor they cover with its logical geometry and
  scale.
- `wait_for_text` waits until text appears. `wait_for_change` waits until a window, monitor or
  region differs from your previous capture of it and then stops changing, and returns the
  settled picture; if nothing changed, it says so. Both give up after 10 seconds by default
  (30 at most), so an agent can wait for a page to load instead of guessing with sleeps. A wait
  that times out ends with "Why:": the session is locked, the window is minimized, hidden or
  closed, something holds the keyboard or covers the screen, or nothing is in the way and the
  content simply did not change. A wait during which the session locks is an error.

Screenshots are downscaled to 1024px wide by default and returned as JPEG alongside a
coordinate-mapping note and a capture handle, so a click can be given in image pixels. OCR always
runs on the full-resolution capture, because recognising text in the downscaled preview finds
nothing. Before reading, the capture's contrast is stretched, a dark theme is inverted to dark
text on light, thin borders around buttons are erased because they hide the label from OCR, and
captures up to about two 1080p monitors are upscaled 2x so small labels are read correctly.
`find_text_on_screen` and `click_text` therefore report absolute screen coordinates directly,
and match multi-word phrases such as `Open File`.

Text matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses, so
`Don't Save` finds `Don’t Save` and `Launch options...` finds `Launch options…` or a misread
`Launch options..`. A target of 8 or more letters also matches text OCR misread slightly (80%
alike or closer), which keeps long file names findable. A whole label ranks before the same word
inside a longer one, so when OCR has read both buttons, `click_text` with `Save` clicks Save, not
`Don't Save`. When several places match equally well, `click_text` clicks nothing and lists their
positions. When nothing matches, `find_text_on_screen`, `click_text` and `wait_for_text` list up
to five closest texts with their screen boxes, how alike they are, and OCR's confidence.

</details>

<details>
<summary><b>Recording</b>, and choosing what to capture</summary>

`start_recording` records one monitor, or the screen area of one window that is on screen, to
`~/Videos/umbriel-mcp/recording-<UTC time>.mp4` (or your `XDG_VIDEOS_DIR`). Audio is off unless
asked for. A recording stops by itself after 30 seconds by default (1 second to 60 minutes
allowed), `stop_recording` stops it sooner and reports the file, and only one runs at a time.
If umbriel-mcp exits, the recording is stopped and the file finished. Recording is observation
like screenshots, so every profile allows it. `wf-recorder` shows nothing on screen while it
records.

When you ask for a screenshot or a recording without saying what to capture, you are asked to
choose: the whole screen (screenshots only), a monitor, or a window. For a recording you are also
asked how long, from 30 seconds to 60 minutes, with 30 seconds preselected, unless you already
said how long. Clients with dialogs show the choices in one; others have the model ask you. When
the model takes a screenshot or starts a recording for its own purposes, it does not ask and
never waits for you.

</details>

<details>
<summary><b>About Umbriel itself</b>: versions, actions and the config schema</summary>

`umbriel_info` reports umbriel-mcp and Umbriel versions, keyboard layouts, submap, color and
tearing state. `list_actions` lists every action `run_action` and keybinds accept, filterable.
`config_options` gives exact config keys with types, defaults and allowed values, from Umbriel's
own schema. `read_config` returns your config or one section such as `keybinds`, plus validation.
These read from the installed `umbriel` command and your config, so they match the version you
run. The schema has no prose descriptions; explanations live in the
[Umbriel documentation](https://docs.noctalia.dev/umbriel/).

</details>

## Changing settings

`set_option` and `reset_option` change one setting, such as `layout.gap` or
`appearance.blur.enabled`; `set_keybind` and `remove_keybind` change keybinds; `add_rule`,
`replace_rule` and `remove_rule` edit rule lists such as `window_rule`, taking a rule as JSON and
a position counted from 1 in the order `read_config` shows. Keys and values are checked against
Umbriel's schema, then the edited config is checked with `umbriel config validate`.

> [!IMPORTANT]
> **Every change needs your approval before anything is written.** Only the changed lines differ
> (comments and formatting are kept), a symlinked config stays a symlink, and Umbriel applies it
> immediately.

<details>
<summary>How approval works in each client</summary>

- In clients that support MCP elicitation (Claude Code 2.1.76+, Codex, Hermes 1.1.2+, VS Code,
  Cursor, opencode v2),
  you get a dialog showing the exact change, with a checkbox for keeping a backup. Only your
  approval writes it; the model cannot answer the dialog. No answer within 10 minutes writes
  nothing. With `approval_policy = "never"`, Codex may decline the dialog without showing it.
- In clients without it (pi, opencode 1.x, Hermes before 1.1.2), the tool writes nothing and returns the change with
  a one-time confirmation code. The model is told to show you the change, ask whether to keep a
  backup, and wait for your answer before calling `apply_config_change`. This relies on the model
  following that instruction, so it is weaker than a dialog. All write tools are marked
  destructive, so a harness permission prompt or extension can ask you as well.
- A code expires after 10 minutes, works once, and is refused if the file changed since the
  preview.

</details>

<details>
<summary>A real approval dialog in pi</summary>

pi does not support MCP dialogs yet, so `umbriel-mcp install pi` also installs a small pi
extension (`~/.pi/agent/extensions/umbriel-approval.ts`, or under `$PI_CODING_AGENT_DIR`) that
asks you in pi's own dialog whenever the model uses a confirmation code: for config changes
(apply, apply without a backup, apply and stop asking this session, or don't apply), for starting
programs, and for choosing what to capture. The model cannot answer that dialog or choose the
session permission for you. Without the extension pi asks in the chat, and `umbriel-mcp doctor`
says so.

If you added the server to pi yourself, or updated with a package manager, run
`umbriel-mcp install pi --only-extension`: it installs or refreshes the dialog and leaves your
registration alone. `umbriel-mcp update` refreshes an installed dialog for you. Pass
`--no-extension` to `install pi` to skip it; `umbriel-mcp uninstall` removes it. The source is in
[`integrations/pi/umbriel-approval.ts`](integrations/pi/umbriel-approval.ts).

</details>

<details>
<summary>Making several changes in a row</summary>

The approval also offers to stop asking for the rest of the session: a checkbox in the dialog,
or, in clients without one, telling the model you don't want to be asked again. Later changes in
that session are then applied straight away with the backup choice you made, and each result says
it was applied without asking and shows the change. The permission ends with the session: a new
harness session asks again. Changes that start programs or weaken a security check (`spawn:`
keybinds, `general.autostart`, security context rules and the like) and changes that come with a
caution still ask every time.

</details>

<details>
<summary>Backups, and what each profile allows</summary>

The approval step asks whether to keep a backup of the previous config. If you say yes, or don't
answer that question, it is saved next to the config as `config.toml.bak-<time>`; say no to avoid
collecting backup files. umbriel-mcp keeps the newest 5 of its own backups and deletes older ones
whenever it writes a new one; start it with `--keep-backups N` to keep more (up to 1000).

Profiles still apply. `read-only` refuses all changes. `no-exec` refuses `spawn:` keybinds and
hot-corner actions, and settings that can start programs, load files, or weaken a security check
(`general.autostart`, `events`, `environment`, `include`, effect shaders, `drm`,
`screencast.disable_dynamic_confirmation`); those need `full`. Disabling your only enabled output
is always refused, and keyboard-layout or `general.mod_key` changes come with a warning.

</details>

## Updating

```sh
umbriel-mcp update            # install the latest release in place
umbriel-mcp update --check    # only report whether one exists
```

`update` downloads the latest release, checks it against `SHA256SUMS`, confirms the new binary
runs and reports the expected version, and only then replaces the old one, so a failed update
leaves the old binary working. Restart your harness afterwards; running sessions keep the old
version, and `umbriel-mcp doctor` lists them. `doctor` also says when a newer version exists.
Nothing checks for updates in the background.

<details>
<summary>Permissions, package managers and release signing</summary>

- If the binary is in a folder you cannot write to, such as `/usr/local/bin`, it asks you to run
  `sudo umbriel-mcp update`. With `sudo` it leaves pi's approval dialog alone and tells you how
  to refresh it yourself.
- If it was installed by a package manager (pacman or makepkg, `cargo install`, Nix), it refuses
  and tells you the package manager's command instead, so the two never disagree.
- Versions before 0.3.0 cannot update themselves to a signed release; run the install script
  once to get 0.3.0, and `umbriel-mcp update` works from then on.
- Releases are signed. `update` and the install script accept a release only if its
  `SHA256SUMS` carries a valid signature from the umbriel-mcp release key, whose public half is
  built into the binary and the script, and only then trust its checksums. A tampered or unsigned
  release is refused. Updates are protected even if the GitHub account were compromised; a first
  install with the script is not, because the script itself comes from GitHub.
- Releases 0.2.3 and older are unsigned, so the script and `update` only install 0.3.0 and newer.

</details>

## Uninstalling

```sh
umbriel-mcp uninstall                 # unregister everywhere and remove the binary
umbriel-mcp uninstall --keep-binary   # only unregister
```

<details>
<summary>What gets removed</summary>

It lists what it will remove and asks once (`--yes` skips the question):

- the `umbriel` server registered with pi, Claude Code, Codex, Hermes, opencode, Cursor, VS
  Code or Zed. Claude Code, Codex and Hermes are unregistered through their own CLIs, and without
  Codex's or Hermes's CLI you are told what to remove by hand; in the others' config files only the
  `umbriel` entry is deleted, and comments, formatting and other servers stay as they were. An
  entry named `umbriel` that runs some other program is left alone.
- the `umbriel-mcp` program itself, when the install script or `umbriel-mcp update` put it
  there. If you run it through a symlink, only the link is removed. For a pacman, cargo or Nix
  install it prints the command to run instead.

Config backups and screen recordings are listed but kept. Restart any running harness
afterwards. Registrations inside a single project (a project's `opencode.json` or
`.cursor/mcp.json`) are not searched; delete those entries by hand.

</details>

## License

[MIT](LICENSE) · Listed in the [MCP Registry](https://registry.modelcontextprotocol.io) as:

mcp-name: io.github.dot-ASH/umbriel-mcp
