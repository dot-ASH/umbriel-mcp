# umbriel-mcp

An MCP server that lets AI agents see and drive a desktop running the Umbriel Wayland compositor.

## Language

**Desktop**:
What Umbriel reports about the screen at one moment: its windows, outputs, workspaces, layer surfaces, the overview and which window is focused. The session lock is not part of it.
_Avoid_: state, seen, snapshot (as a noun on its own)

**Output**:
One display Umbriel lays windows out on, with a logical position, size and scale. "Monitor" is fine in sentences written for people.
_Avoid_: monitor (in names), screen, display

**Desktop extent**:
The smallest rectangle around every enabled output, in logical pixels. It is the area the pointer can reach and a whole-screen capture covers; an output switched off to save power still counts.
_Avoid_: layout, screen size
