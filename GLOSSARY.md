# umbriel-mcp

An MCP server that lets AI agents see and drive a desktop running the Umbriel Wayland compositor.

## Language

**Desktop**:
What Umbriel reports about the screen at one moment: its windows, outputs, workspaces, layer surfaces, the overview and which window is focused. The session lock is not part of it.
_Avoid_: state, seen, snapshot (as a noun on its own)

**Output**:
One display Umbriel lays windows out on, with a logical position, size and scale. "Monitor" is fine in sentences written for people.
_Avoid_: monitor (in names), screen, display

**Checked action**:
An action umbriel-mcp sends to Umbriel and then confirms in the Desktop, answering with what changed or, when nothing did, with the state that held instead.
_Avoid_: verified action, acted

**Input**:
A pointer or keyboard event umbriel-mcp sends as if the user made it, together with the answer saying where it went.
_Avoid_: input action, gesture

**Config change**:
A request to alter the user's Umbriel config, which is checked against Umbriel's schema, prepared, and only written after the user approves it.
_Avoid_: edit, modification

**Turn**:
A call's place among the calls that name the same window, taken in the order they arrive. A call starts when the calls before it have finished, except that `wait_for_text` and `wait_for_change` hold up no later call.
_Avoid_: ticket, slot, lock

**Approval**:
The user's yes to one request, either a config change or starting a program, given in a dialog or by redeeming a one-time confirmation code. It can be extended to later requests of the same kind for the rest of the session.
_Avoid_: permission, confirmation (for the yes itself)

**Installed app**:
A program with an entry in the user's app menu, which umbriel-mcp starts with that entry's own command. One that gives no command line (a terminal, an app inside one, or a launcher that runs commands) opens without an approval.
_Avoid_: application, desktop entry (in names), program (which is anything that can be started)

**Harness**:
A program that runs an agent and connects it to umbriel-mcp, such as pi, Claude Code or Zed.
_Avoid_: client (in names), editor, host

**Desktop extent**:
The smallest rectangle around every enabled output, in logical pixels. It is the area the pointer can reach and a whole-screen capture covers; an output switched off to save power still counts.
_Avoid_: layout, screen size
